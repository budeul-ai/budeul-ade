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
    result["answer_chunk"] = json!("");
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
    let end = text.floor_char_boundary(end);
    if start == end && end != text.len() {
        return Err(SMALL);
    }
    result["answer_chunk"] = json!(&text[start..end]);
    result["has_more"] = json!(end < text.len());
    result["next_page_token"] = json!(format!("{prefix}{end}"));
    Ok(result)
}

pub fn render(reply: Reply) -> Result<Value> {
    let data = match reply {
        Reply::Value(v) => return Ok(v),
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
            let page = answer_page(result, answer, &prefix, start, budget)?;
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
