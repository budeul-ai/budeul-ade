//! MCP page sizing runs only after the SQLite transaction has completed.
use crate::{
    Result,
    command::{EVENT_PAGE as PAGE, Reply, TurnData, View},
};
use rmcp::model::CallToolResult;
use serde_json::{Value, json};
const SMALL: crate::Error = crate::Error::BudgetTooSmall;
fn encoded_size(value: &Value) -> usize {
    serde_json::to_vec(&CallToolResult::structured(value.clone())).map_or(usize::MAX, |v| v.len())
}

fn answer_page(
    mut result: Value,
    key: &str,
    answer: Option<String>,
    prefix: &str,
    start: usize,
    budget: usize,
) -> Result<Value> {
    let Some(text) = answer else {
        if start != 0 {
            return Err(crate::Error::InvalidCursor);
        }
        result["has_more"] = json!(false);
        return Ok(result);
    };
    if !text.is_char_boundary(start) {
        return Err(crate::Error::InvalidCursor);
    }
    // Reserve the largest possible cursor. Each input byte occurs in structured
    // JSON and in an escaped JSON string. Count both in one pass, then verify
    // the complete serialized result in the caller.
    result[key] = json!("");
    result["has_more"] = json!(false);
    result["next_page_token"] = json!(format!("{prefix}{}", text.len()));
    let mut left = budget.saturating_sub(encoded_size(&result));
    let mut end = start;
    for byte in text[start..].bytes() {
        let size = match byte {
            b'"' | b'\\' => 6,
            b'\n' | b'\t' | b'\r' | 8 | 12 => 5,
            0..=31 => 13,
            _ => 2,
        };
        if size > left {
            break;
        }
        left -= size;
        end += 1;
    }
    let mut end = text.floor_char_boundary(end);
    // The conservative cursor reservation may obscure an exact first
    // character fit. The caller always checks the actual envelope.
    if start == end
        && let Some(first) = text[start..].chars().next()
    {
        end += first.len_utf8();
    }
    result[key] = json!(&text[start..end]);
    result["has_more"] = json!(end < text.len());
    result["next_page_token"] = json!(format!("{prefix}{end}"));
    Ok(result)
}

pub fn render(reply: Reply) -> Result<Value> {
    let data = match reply {
        Reply::Value(v) => return Ok(v),
        Reply::Text(t) => {
            let page = answer_page(t.body, t.key, Some(t.text), &t.prefix, t.start, t.max_bytes)?;
            return (encoded_size(&page) <= t.max_bytes)
                .then_some(page)
                .ok_or(SMALL);
        }
        Reply::Page(page) => return collection(*page),
        Reply::Turn(d) => d,
    };
    let TurnData {
        request: a,
        mut result,
        answer,
        mut events,
        start,
        prefix,
    } = *data;
    let budget = a.max_bytes.unwrap_or(60 * 1024) as usize;
    match a.view {
        Some(View::Status) => {
            return (encoded_size(&result) <= budget)
                .then_some(result)
                .ok_or(SMALL);
        }
        Some(View::Answer) => {
            let page = answer_page(result, "answer_chunk", answer, &prefix, start, budget)?;
            return (encoded_size(&page) <= budget).then_some(page).ok_or(SMALL);
        }
        None => {
            if let Some(answer) = answer {
                result["answer"] = json!(answer);
            }
        }
        Some(View::Events) => (),
    }
    let count = events.len();
    if a.view == Some(View::Events) {
        // A single event is atomic. Return an explicit error if it cannot fit.
        let mut n = count.min(PAGE as usize);
        loop {
            let seq = start + n;
            result["next_page_token"] = json!(format!("{prefix}{seq}"));
            result["has_more"] = json!(n < count);
            result["events"] = json!(&events[..n]);
            if encoded_size(&result) <= budget {
                return Ok(result);
            }
            if n <= 1 {
                return Err(SMALL);
            }
            n /= 2;
        }
    }
    result["has_more"] = json!(count > PAGE as usize);
    events.truncate(PAGE as usize);
    result["next_cursor"] = events
        .last()
        .map_or_else(|| json!(a.cursor), |e| e["seq"].clone());
    result["events"] = Value::Array(events);
    Ok(result)
}

// Measure serialized rows in both the structured result and its escaped text
// copy. Check the final result with rmcp too, outside the writer lock.
fn row_size(row: &Value) -> Result<usize> {
    let text = row.to_string();
    Ok(text.len()
        + serde_json::to_vec(&text)
            .map_err(|_| crate::Error::InternalFailure)?
            .len()
        - 2)
}

fn collection(page: crate::command::Page) -> Result<Value> {
    let mut body = page.body;
    body[page.key] = json!([]);
    body["has_more"] = json!(false);
    let mut content = Vec::new();
    let mut cost = 0;
    let total = page.rows.len();
    for (mut value, cursor) in page.rows {
        let mut delta = row_size(&value)? + if content.is_empty() { 0 } else { 2 };
        let last = body["next_cursor"].take();
        body["next_cursor"] = Value::String(cursor);
        let more = content.len() + 1 < total || page.more;
        body["has_more"] = json!(more);
        let envelope = encoded_size(&body);
        if content.is_empty()
            && envelope + delta > page.max_bytes
            && let Some(item) = value.as_object_mut()
            && item.remove("answer").is_some()
        {
            // Escaping can expand a short answer beyond the entire MCP budget.
            // Keep the reference and let turn_read supply the exact bytes.
            item.insert("answer_omitted".into(), json!(true));
            delta = row_size(&value)?;
        }
        if envelope + cost + delta > page.max_bytes {
            if content.is_empty() {
                return Err(SMALL);
            }
            body["next_cursor"] = last;
            body["has_more"] = json!(true);
            break;
        }
        cost += delta;
        content.push(value);
    }
    body[page.key] = Value::Array(content);
    (encoded_size(&body) <= page.max_bytes)
        .then_some(body)
        .ok_or(SMALL)
}
