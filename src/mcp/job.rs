use super::*;
use std::sync::{Arc, Mutex};

const RETAIN: usize = 32 << 20;
const MAX_ROW: usize = 4 << 20;
const PAGE: usize = 192 << 10;

#[derive(Default)]
struct State {
    finished: bool,
    cancelled: bool,
    error: Option<String>,
    progress: Value,
    summary: Value,
    rows: Vec<Vec<u8>>,
    count: usize,
    bytes: usize,
}
impl State {
    fn push(&mut self, v: &Value) -> io::Result<()> {
        self.count += 1;
        if self.rows.len() + 1 != self.count {
            return Ok(());
        }
        let data = serde_json::to_vec(v)?;
        if self.bytes + data.len() + 32 <= RETAIN {
            self.bytes += data.len() + 32;
            self.rows.push(data);
        }
        Ok(())
    }
}
pub(super) struct Job {
    pub(super) id: u64,
    pub(super) request: Value,
    pub(super) background: bool,
    pub(super) cancel: Cancel,
    op: String,
    token: Option<Value>,
    data: Mutex<State>,
}
impl Job {
    pub(super) fn new(
        id: u64,
        request: Value,
        op: String,
        background: bool,
        token: Option<Value>,
    ) -> Self {
        Self {
            id,
            request,
            background,
            op,
            cancel: Cancel::default(),
            token,
            data: Mutex::new(State::default()),
        }
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.data.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(super) fn finished(&self) -> bool {
        self.lock().finished
    }
    pub(super) fn page(&self, offset: usize, limit: usize) -> Value {
        let state = self.lock();
        let status = if state.cancelled {
            "cancelled"
        } else if state.error.is_some() {
            "failed"
        } else if state.finished {
            "completed"
        } else if self.cancel.cancelled() {
            "cancelling"
        } else {
            "running"
        };
        let mut size = 0;
        let mut records = Vec::new();
        for data in state.rows.iter().skip(offset).take(limit) {
            if size != 0 && size + data.len() > PAGE {
                break;
            }
            size += data.len();
            records.push(serde_json::from_slice::<Value>(data).expect("stored JSON"));
        }
        let next = offset + records.len();
        json!({"job_id":self.id,"tool":self.op,"status":status,"progress":state.progress,
            "summary":state.summary,"error":state.error,"records":records,
            "total_records":state.count,"retained":state.rows.len(),
            "truncated":state.rows.len()<state.count,
            "next_offset":(next<state.rows.len()).then_some(next)})
    }
    fn event(&self, bytes: &[u8]) -> io::Result<()> {
        let mut entry: Value = serde_json::from_slice(bytes)?;
        let mut state = self.lock();
        match entry["event"].as_str() {
            Some("progress") => {
                state.progress = entry["data"].take();
                if let Some(token) = &self.token {
                    let progress = state.progress["scanned"]
                        .as_u64()
                        .or_else(|| state.progress["bytes"].as_u64());
                    let total = state.progress["total"].as_u64();
                    if let Some(p) = progress {
                        let mut params = json!({"progressToken":token,"progress":p,"message":format!("{} bytes processed",p)});
                        if let Some(t) = total.filter(|&t| t > 0) {
                            params["total"] = t.into()
                        }
                        drop(state);
                        send(
                            &json!({"jsonrpc":"2.0","method":"notifications/progress","params":params}),
                        )?;
                    }
                }
            }
            Some("summary") => state.summary = entry["data"].take(),
            Some("found") => state.push(&entry["data"])?,
            _ if self.op == "rescue_formats" => {
                for item in entry
                    .as_array()
                    .ok_or_else(|| io::Error::other("invalid format list"))?
                {
                    state.push(item)?
                }
            }
            _ if self.op == "rescue_inspect" => {
                if let Some(parts) = entry.get_mut("partitions").map(Value::take) {
                    for item in parts
                        .as_array()
                        .ok_or_else(|| io::Error::other("invalid partition list"))?
                    {
                        state.push(item)?
                    }
                    entry.as_object_mut().unwrap().remove("partitions");
                }
                state.summary = entry;
            }
            _ => state.push(&entry)?,
        }
        Ok(())
    }
    pub(super) fn run(self: Arc<Self>, invocation: catalog::Invocation) {
        let mut sink = Sink {
            job: &self,
            line: Vec::new(),
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let result = execute(invocation.cli, &self.cancel, &mut sink);
            // Keep a temporary inline fragment map alive until assembly returns.
            drop(invocation._map);
            result.and_then(|_| sink.flush())
        }))
        .unwrap_or_else(|_| Err(io::Error::other("recovery worker interrupted")));
        let failed = result.is_err();
        let stopped = self.cancel.cancelled();
        {
            let mut state = self.lock();
            state.finished = true;
            state.cancelled = stopped && (failed || state.summary["cancelled"] == true);
            state.error = result.err().map(|e| e.to_string());
        }
        if !self.background {
            let page = self.page(0, 64);
            let error = failed || page["status"] == "cancelled";
            let _ = answer(self.request.clone(), tool_result(page, error));
        }
    }
}

// Retain only complete JSON lines. A response is never interleaved with
// protocol frames, even when a tool reports thousands of findings.
struct Sink<'a> {
    job: &'a Job,
    line: Vec<u8>,
}
impl Write for Sink<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        for part in buf.split_inclusive(|&b| b == b'\n') {
            if self.line.len() + part.len() > MAX_ROW {
                return Err(io::Error::other(
                    "single result too large, narrow your query",
                ));
            }
            self.line.extend_from_slice(part);
            if self.line.last() == Some(&b'\n') {
                self.job.event(&self.line)?;
                self.line.clear()
            }
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        if self.line.is_empty() {
            Ok(())
        } else {
            Err(io::Error::other("incomplete result"))
        }
    }
}
