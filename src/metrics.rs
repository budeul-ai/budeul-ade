//! Opt-in benchmark instrumentation. Only emit statement counts. The whole
//! state request runs synchronously on the same blocking thread.
use rusqlite::{Connection, trace::TraceEventCodes};
use std::cell::Cell;
thread_local! {static COUNT:Cell<usize>=const {Cell::new(0)};}
pub fn attach(connection: &Connection) {
    connection.trace_v2(
        TraceEventCodes::SQLITE_TRACE_STMT,
        Some(|_| COUNT.set(COUNT.get() + 1)),
    );
}
pub struct Request;
pub fn begin() -> Request {
    COUNT.set(0);
    Request
}
impl Drop for Request {
    fn drop(&mut self) {
        eprintln!("state_statements {}", COUNT.get());
    }
}
