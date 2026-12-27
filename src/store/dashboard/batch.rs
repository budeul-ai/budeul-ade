//! Bounded summary and details share one WAL snapshot. SQLite resolves the
//! latest row IDs using the session_turns index. Only requested turns bring
//! answer, receipt and patch bodies into memory, one turn at a time.
use super::{Db, OUTPUT_LIMIT, export};
use crate::{
    Result,
    config::{Config, digest},
    store::{STORAGE, approval, settings},
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

struct Detail {
    session: usize,
    index: usize,
    id: String,
}

fn parse(text: String) -> Result<Value> {
    serde_json::from_str(&text).map_err(|_| STORAGE)
}

pub(super) fn load(
    db: &Connection,
    cfg: &Config,
    control: bool,
    metadata: bool,
    args: &Value,
) -> Result<Vec<Value>> {
    let selected = args["format"] == "selection";
    let history = selected && args["history"] == true;
    let pin = args["session_id"].as_str();
    let requested = args["turn_id"].as_str();
    let mut sessions = Vec::new();
    let mut ids = Vec::new();
    let recovery = if control {
        "(SELECT turn_id FROM denied_sessions WHERE session_id=s.id AND consumed=0)"
    } else {
        "NULL"
    };
    let bulk = if control && args["format"] == "histories" {
        let ids: Vec<String> = serde_json::from_value(args["session_ids"].clone())
            .map_err(|_| crate::Error::InvalidArguments)?;
        if !crate::command::valid_sessions(&ids) {
            return Err(crate::Error::InvalidArguments);
        }
        Some((args["session_ids"].to_string(), ids.len()))
    } else {
        None
    };
    let (base, order, parameter) = match &bulk {
        Some((list, _)) => (
            "json_each(?1) j JOIN sessions s ON s.id=j.value",
            "j.key",
            Some(list.as_str()),
        ),
        None => ("sessions s", "(s.id=?1) DESC,latest DESC,s.rowid DESC", pin),
    };
    let mut stmt = db
        .prepare_cached(&format!(
            "SELECT s.id,s.closed,s.rowid,l.label,{recovery},
        (SELECT MAX(rowid) FROM turns WHERE session_id=s.id) AS latest,
        (SELECT COUNT(*) FROM turns WHERE session_id=s.id)
        FROM {base} LEFT JOIN session_labels l ON s.id=l.session_id
        ORDER BY {order} LIMIT 50"
        ))
        .db()?;
    let mut rows = stmt.query([parameter]).db()?;
    let mut counts = Vec::new();
    while let Some(row) = rows.next().db()? {
        let id: String = row.get(0).db()?;
        let count: i64 = row.get(6).db()?;
        let mut entry = json!({"id":id,"closed":row.get::<_,bool>(1).db()?,"number":row.get::<_,i64>(2).db()?,
            "resumeTurnId":row.get::<_,Option<String>>(4).db()?,"label":row.get::<_,Option<String>>(3).db()?,
            "turns":[],"configuration":null});
        if entry["resumeTurnId"].is_null() {
            entry.as_object_mut().ok_or(STORAGE)?.remove("resumeTurnId");
        }
        if selected || bulk.is_some() {
            entry["turnCount"] = json!(count);
        }
        sessions.push(entry);
        ids.push(id);
        counts.push(count);
    }
    if bulk.is_some_and(|(_, count)| sessions.len() != count) {
        return Err(crate::Error::SessionNotFound);
    }
    if sessions.is_empty() {
        return Ok(sessions);
    }
    if control {
        let mut stmt = db
            .prepare_cached(
                "SELECT j.key,s.revision,s.choice FROM json_each(?1) j
            LEFT JOIN session_settings s ON s.session_id=j.value WHERE NOT ?2 OR j.key=0",
            )
            .db()?;
        let mut rows = stmt.query(params![json!(ids).to_string(), selected]).db()?;
        while let Some(row) = rows.next().db()? {
            let i = row.get::<_, u32>(0).db()? as usize;
            let revision = row.get::<_, Option<i64>>(1).db()?.unwrap_or(0);
            let settings = row
                .get::<_, Option<String>>(2)
                .db()?
                .map(|s| serde_json::from_str(&s).map_err(|_| STORAGE))
                .transpose()?
                .unwrap_or_default();
            sessions[i]["configuration"] = settings::describe(cfg, &ids[i], revision, settings);
        }
    }

    let control_fields = if control {
        "t.request_id,
         (SELECT request_id FROM followups WHERE parent_id=t.id AND status='pending'),
         (SELECT effective FROM turn_settings WHERE turn_id=t.id)"
    } else {
        "NULL,NULL,NULL"
    };
    let mut stmt=db.prepare_cached(&format!("SELECT j.key,t.id,t.status,t.created_at,t.finished_at,t.error,t.exit_code,t.cost_usd,c.target,
        (SELECT max(seq) FROM events WHERE turn_id=t.id),
        (SELECT status FROM followups WHERE parent_id=t.id ORDER BY rowid DESC LIMIT 1),
        (SELECT CASE WHEN json_valid(body) THEN json_extract(body,'$.capture') END FROM artifacts WHERE turn_id=t.id AND kind='turn_receipt'),
        (SELECT json_group_array(text) FROM (SELECT text FROM events WHERE turn_id=t.id AND kind='state' ORDER BY seq LIMIT 8)),
        (SELECT json_group_array(json_object('id',turn_id,'kind',kind,'sha256',sha256)) FROM
            (SELECT turn_id,kind,sha256 FROM artifacts WHERE turn_id=t.id ORDER BY kind)),
        {control_fields}
        FROM json_each(?1) j CROSS JOIN turns t ON t.rowid IN
         (SELECT rowid FROM turns WHERE session_id=j.value ORDER BY rowid DESC LIMIT 20)
        LEFT JOIN checks c ON c.turn_id=t.id
        WHERE NOT ?2 OR j.key=0 OR t.rowid=(SELECT MAX(rowid) FROM turns WHERE session_id=j.value)
        ORDER BY j.key,t.rowid DESC")).db()?;
    let mut rows = stmt
        .query(params![
            json!(ids).to_string(),
            selected && args["search_index"] != true
        ])
        .db()?;
    let mut details = Vec::new();
    while let Some(row) = rows.next().db()? {
        let i = row.get::<_, u32>(0).db()? as usize;
        let id: String = row.get(1).db()?;
        let turns = sessions[i]["turns"].as_array_mut().ok_or(STORAGE)?;
        let index = turns.len();
        let status: String = row.get(2).db()?;
        let mut turn = json!({"id":id,"status":status,"start":row.get::<_,i64>(3).db()?,
            "end":row.get::<_,Option<i64>>(4).db()?,"target":row.get::<_,Option<String>>(8).db()?,
            "events":row.get::<_,i64>(9).db()?,"number":counts[i]-index as i64});
        if !selected || i == 0 {
            turn["error"] = json!(row.get::<_, Option<String>>(5).db()?);
            turn["exit"] = json!(row.get::<_, Option<i32>>(6).db()?);
            turn["cost"] = json!(row.get::<_, Option<f64>>(7).db()?);
            turn["followup"] = json!(row.get::<_, Option<String>>(10).db()?);
            turn["capture"] = json!(row.get::<_, Option<String>>(11).db()?);
            turn["states"] = parse(row.get(12).db()?)?;
            turn["artifacts"] = parse(row.get(13).db()?)?;
        }
        if control {
            if status == "running"
                && let Some(item) = approval::pending(db, &id)?
            {
                turn["approval"] = item;
            }
            if !selected || i == 0 {
                turn["requestTag"] = json!(digest(row.get::<_, String>(14).db()?));
                turn["pendingTag"] = json!(row.get::<_, Option<String>>(15).db()?.map(digest));
                if let Some(body) = row.get::<_, Option<String>>(16).db()? {
                    turn["execution"] = settings::public_turn(&body)?;
                }
            }
        }
        turns.push(turn);
        if !metadata && (!selected || i == 0) {
            details.push(Detail {
                session: i,
                index,
                id,
            });
        }
    }
    if selected && !history && !details.is_empty() {
        let at = details
            .iter()
            .position(|d| Some(d.id.as_str()) == requested)
            .unwrap_or(0);
        let chosen = details.swap_remove(at);
        details.clear();
        details.push(chosen);
    }
    if !details.is_empty() {
        read_details(
            db,
            &mut sessions,
            &details,
            if selected && !history {
                Some(args)
            } else {
                None
            },
        )?;
    }
    Ok(sessions)
}

fn read_details(
    db: &Connection,
    sessions: &mut [Value],
    details: &[Detail],
    selection: Option<&Value>,
) -> Result<()> {
    let ids: Vec<&str> = details.iter().map(|d| d.id.as_str()).collect();
    let mut remaining = OUTPUT_LIMIT;
    let mut stmt=db.prepare_cached("SELECT j.key,CASE WHEN t.status='succeeded' THEN t.answer END,
        p.body,p.sha256,x.body,x.sha256,r.body,r.sha256,
        (SELECT json_group_array(json_object('kind',kind,'text',text)) FROM
          (SELECT kind,text FROM events WHERE turn_id=t.id AND kind IN ('assistant','tool') AND seq>?2 ORDER BY seq LIMIT 128))
        FROM json_each(?1) j CROSS JOIN turns t ON t.id=j.value
        LEFT JOIN artifacts p ON p.turn_id=t.id AND p.kind='patch'
        LEFT JOIN artifacts x ON x.turn_id=t.id AND x.kind='tests'
        LEFT JOIN artifacts r ON r.turn_id=t.id AND r.kind='turn_receipt'").db()?;
    let mut after = 0;
    if let Some(args) = selection {
        let d = &details[0];
        let t = &sessions[d.session]["turns"][d.index];
        if args["known_turn_id"] == d.id && t["end"].is_null() {
            let last = t["events"].as_i64().unwrap_or_default();
            after = args["after_seq"]
                .as_i64()
                .filter(|n| (0..=last).contains(n))
                .unwrap_or(0);
        }
    }
    let mut rows = stmt.query(params![json!(ids).to_string(), after]).db()?;
    for (i, d) in details.iter().enumerate() {
        let row = rows.next().db()?.ok_or(STORAGE)?;
        if row.get::<_, u32>(0).db()? as usize != i {
            return Err(STORAGE);
        }
        let t = &mut sessions[d.session]["turns"][d.index];
        let mut content = match assemble(row, t, &d.id) {
            Ok(value) => value,
            Err(crate::Error::ArtifactMismatch | crate::Error::ReceiptUnavailable) => {
                json!({"unverified":true})
            }
            Err(code) => return Err(code),
        };
        if after > 0 {
            content["afterSeq"] = json!(after);
        }
        let bytes = serde_json::to_vec(&content).map_err(|_| STORAGE)?;
        if bytes.len() > remaining {
            break;
        }
        remaining -= bytes.len();
        if let Some(args) = selection
            && !t["end"].is_null()
            && content["unverified"] != true
        {
            let fingerprint = digest(bytes);
            t["outputDigest"] = json!(fingerprint);
            if args["known_turn_id"] == d.id && args["output_digest"] == fingerprint {
                t["outputUnchanged"] = json!(true);
                continue;
            }
        }
        t["output"] = content;
    }
    Ok(())
}

fn assemble(row: &rusqlite::Row<'_>, turn: &Value, id: &str) -> Result<Value> {
    let mut content = json!({});
    if !turn["end"].is_null() {
        let mut files = Vec::new();
        for (offset, kind) in [(2, "patch"), (4, "tests"), (6, "turn_receipt")] {
            if let Some(body) = row.get::<_, Option<String>>(offset).db()? {
                files.push((
                    kind.to_owned(),
                    body,
                    row.get::<_, String>(offset + 1).db()?,
                ));
            }
        }
        let bundle = export::verified(id, files)?;
        let answer: Option<String> = row.get(1).db()?;
        if json!(answer.as_ref().map(digest)) != bundle.receipt["answer_sha256"]
            || bundle.receipt["status"] != turn["status"]
        {
            return Err(crate::Error::ArtifactMismatch);
        }
        content["answer"] = json!(answer);
        content["model"] = bundle.receipt["model"].clone();
        if bundle.receipt["evidence_withheld"] == false {
            for (kind, body, _) in bundle.files {
                match kind.as_str() {
                    "patch" => content["patch"] = Value::String(body),
                    "tests" => {
                        content["tests"] = Value::Array(
                            body.lines()
                                .filter_map(|l| serde_json::from_str(l).ok())
                                .collect(),
                        )
                    }
                    _ => (),
                }
            }
        }
    }
    let mut progress: Vec<Value> =
        serde_json::from_str(&row.get::<_, String>(8).db()?).map_err(|_| STORAGE)?;
    if let (Some(last), Some(answer)) = (progress.last(), content["answer"].as_str())
        && last["kind"] == "assistant"
        && last["text"]
            .as_str()
            .is_some_and(|text| answer == text || (text.len() >= 4093 && answer.starts_with(text)))
    {
        progress.pop();
    }
    content["progress"] = json!(progress);
    Ok(content)
}
