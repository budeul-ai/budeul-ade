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
    // Measure the envelope with `true` and no cursor digits, the smallest case.
    // Each input byte occurs in structured JSON and in an escaped JSON string.
    // Count both in one pass, then verify the complete result in the caller.
    result["answer_chunk"] = json!("");
    result["has_more"] = json!(true);
    result["next_page_token"] = json!(prefix);
    let mut left = budget.saturating_sub(encoded_size(&result));
    let mut end = start;
    for byte in text[start..].bytes() {
        let size = match byte {
            b'"' | b'\\' => 6,
            b'\n' | b'\t' | b'\r' | 8 | 12 => 5,
            0..=31 => 13,
            _ => 2,
        };
        // Both copies also carry this position's cursor digits and, at the end,
        // the extra byte of `false`. The total only grows, so stop at a miss.
        let next = end + 1;
        let tail = next.ilog10() as usize + 1 + usize::from(next == text.len());
        if size + 2 * tail > left {
            break;
        }
        left -= size;
        end = next;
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

#[cfg(test)]
mod tests {
    use super::*;

    const PREFIX: &str = "a:turn:";

    fn page(text: &str, start: usize, end: usize) -> Value {
        json!({
            "status": "succeeded",
            "answer_chunk": &text[start..end],
            "has_more": end < text.len(),
            "next_page_token": format!("{PREFIX}{end}"),
        })
    }

    fn read(text: &str, start: usize, budget: usize) -> Result<Value> {
        let result = json!({"status": "succeeded"});
        answer_page(result, Some(text.to_owned()), PREFIX, start, budget)
    }

    // Each page comes back at its measured size. One byte less gives the
    // previous boundary, or an error when not even one character fits.
    fn check_pages(text: &str, start: usize) {
        for (offset, c) in text[start..].char_indices() {
            let previous = start + offset;
            let want = page(text, start, previous + c.len_utf8());
            let budget = encoded_size(&want);
            assert_eq!(read(text, start, budget).ok(), Some(want));
            let below = read(text, start, budget - 1);
            if previous == start {
                assert!(matches!(below, Err(crate::Error::BudgetTooSmall)));
            } else {
                assert_eq!(below.ok(), Some(page(text, start, previous)));
            }
        }
    }

    #[test]
    fn exact_budget_fits_a_non_final_character() {
        check_pages("ab", 0);
    }

    #[test]
    fn cursor_digits_are_charged_as_sent() {
        // Crosses 9 to 10 and 99 to 100.
        check_pages(&"x".repeat(101), 0);
    }

    #[test]
    fn escapes_and_utf8_are_charged_in_both_copies() {
        let text = "a\"\\\n\u{1}\u{e9}\u{d55c}\u{1f600}b";
        for (start, _) in text.char_indices() {
            check_pages(text, start);
        }
    }

    #[test]
    fn invalid_cursors_are_rejected() {
        // Inside a character, past the end, and without an answer.
        for (answer, start) in [(Some("\u{e9}"), 1), (Some("\u{e9}"), 3), (None, 1)] {
            let answer = answer.map(str::to_owned);
            let result = answer_page(json!({}), answer, PREFIX, start, usize::MAX);
            assert!(matches!(result, Err(crate::Error::InvalidCursor)));
        }
        // The end itself is valid and gives an empty final page.
        let want = page("\u{e9}", 2, 2);
        let budget = encoded_size(&want);
        assert_eq!(read("\u{e9}", 2, budget).ok(), Some(want));
    }
}
