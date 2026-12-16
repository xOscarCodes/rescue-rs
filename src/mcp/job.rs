use super::*;
use std::sync::{Arc, Mutex};

const RETAIN: usize = 32 << 20;
const MAX_LINE: usize = 4 << 20;
// Keep a complete JSON-RPC response below 192 KiB. Structured data also
// appears as escaped text, so each serialized byte can cost three bytes.
// Leave room for two 8 KiB fields, the escaped error and the envelope,
// including up to 24 KiB for a fully escaped 4096-byte request ID.
const PAGE_RECORDS: usize = 32 << 10;
const MAX_FIELD: usize = 8 << 10;
const MAX_ERROR: usize = 512;
const MAX_WARNINGS: usize = 16;
const INLINE_FRAGMENTS: usize = 256;

fn bounded_field(mut value: Value) -> io::Result<Value> {
    lossless(&mut value);
    let size = serde_json::to_vec(&value)?.len();
    if size > MAX_FIELD {
        return Ok(json!({"truncated":true, "serialized_bytes":size}));
    }
    Ok(value)
}

fn bounded_error(mut error: String) -> String {
    if error.len() > MAX_ERROR {
        error.truncate(error.floor_char_boundary(MAX_ERROR));
        error.push('…');
    }
    error
}

#[derive(Default)]
struct State {
    finished: bool,
    cancelled: bool,
    error: Option<String>,
    progress: Value,
    last_progress: Option<u64>,
    summary: Value,
    clipped: bool,
    rows: Vec<Vec<u8>>,
    count: usize,
    bytes: usize,
}
impl State {
    fn push(&mut self, mut v: Value) -> io::Result<()> {
        self.count += 1;
        if self.rows.len() + 1 != self.count {
            return Ok(());
        }
        // Charge after converting large integers to strings. Preserve
        // pagination even for a single record with an oversized path.
        lossless(&mut v);
        let mut data = serde_json::to_vec(&v)?;
        if data.len() > PAGE_RECORDS {
            self.clipped = true;
            let mut marker = json!({"truncated":true, "serialized_bytes":data.len()});
            if let Some(id) = v
                .get("id")
                .filter(|id| id.as_str().is_some_and(|s| s.len() <= 20) || id.is_u64())
            {
                marker["id"] = id.clone();
            }
            data = serde_json::to_vec(&marker)?;
        }
        if self.bytes + data.len() + 32 <= RETAIN {
            self.bytes += data.len() + 32;
            self.rows.push(data);
        }
        Ok(())
    }
    fn push_all(&mut self, values: Value) -> io::Result<()> {
        let Value::Array(items) = values else {
            return Err(io::Error::other("expected an array of records"));
        };
        items.into_iter().try_for_each(|item| self.push(item))
    }
    fn update_progress(&mut self, data: Value) -> io::Result<Option<u64>> {
        let position = data["scanned"].as_u64().or_else(|| data["bytes"].as_u64());
        if position < self.last_progress {
            return Ok(None);
        }
        self.progress = bounded_field(data)?;
        if position == self.last_progress {
            return Ok(None);
        }
        self.last_progress = position;
        Ok(position)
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
            let needed = data.len() + usize::from(size != 0);
            if size + needed > PAGE_RECORDS {
                break;
            }
            size += needed;
            records.push(serde_json::from_slice::<Value>(data).expect("stored JSON"));
        }
        let next = offset + records.len();
        json!({"job_id":self.id,"tool":self.op,"status":status,"progress":state.progress,
            "summary":state.summary,"error":state.error,"records":records,
            "total_records":state.count,"retained":state.rows.len(),
            "truncated":state.rows.len()<state.count || state.clipped,
            "next_offset":(next<state.rows.len()).then_some(next)})
    }
    fn event(&self, bytes: &[u8]) -> io::Result<()> {
        let mut entry: Value = serde_json::from_slice(bytes)?;
        let mut state = self.lock();
        match entry["event"].as_str() {
            Some("progress") => {
                let total = entry["data"]["total"].as_u64();
                let position = state.update_progress(entry["data"].take())?;
                if let (Some(token), Some(p)) = (&self.token, position) {
                    let mut params = json!({"progressToken":token,"progress":p,"message":format!("{} bytes processed",p)});
                    if let Some(t) = total.filter(|&t| t > 0 && p <= t) {
                        params["total"] = t.into()
                    }
                    drop(state);
                    send(
                        &json!({"jsonrpc":"2.0","method":"notifications/progress","params":params}),
                    )?;
                }
            }
            Some("summary") => state.summary = bounded_field(entry["data"].take())?,
            Some("found") => state.push(entry["data"].take())?,
            _ if self.op == "rescue_formats" => state.push_all(entry)?,
            _ if matches!(
                self.op.as_str(),
                "rescue_inspect" | "rescue_load_backup" | "rescue_write_layout"
            ) || (matches!(self.op.as_str(), "rescue_testdisk" | "rescue_testdisk_copy")
                && entry.get("partitions").is_some()) =>
            {
                let report = entry
                    .as_object_mut()
                    .ok_or_else(|| io::Error::other("invalid disk layout"))?;
                if let Some(mut parts) = report.remove("partitions") {
                    // Keep each optional CHS range with its own paged partition
                    // instead of letting the geometry summary exceed a page.
                    if let Some(ranges) = report
                        .get_mut("geometry")
                        .and_then(Value::as_object_mut)
                        .and_then(|g| g.remove("ranges"))
                    {
                        let rows = parts
                            .as_array_mut()
                            .ok_or_else(|| io::Error::other("missing partitions"))?;
                        let ranges = match ranges {
                            Value::Array(ranges) if ranges.len() == rows.len() => ranges,
                            _ => return Err(io::Error::other("mismatched geometry")),
                        };
                        for (partition, range) in rows.iter_mut().zip(ranges) {
                            partition["chs"] = range;
                        }
                    }
                    state.push_all(parts)?;
                }
                if let Some(warnings) = report.get_mut("warnings").and_then(Value::as_array_mut)
                    && warnings.len() > MAX_WARNINGS
                {
                    let count = warnings.len();
                    warnings.truncate(MAX_WARNINGS);
                    report.insert("warning_count".into(), count.into());
                    report.insert("warnings_truncated".into(), true.into());
                }
                state.summary = bounded_field(entry)?;
            }
            _ if self.op == "rescue_assemble"
                && entry["fragments"]
                    .as_array()
                    .is_some_and(|r| r.len() > INLINE_FRAGMENTS) =>
            {
                let fragments = entry
                    .as_object_mut()
                    .and_then(|report| report.remove("fragments"))
                    .ok_or_else(|| io::Error::other("invalid assembly report"))?;
                state.push_all(fragments)?;
                entry["fragment_count"] = state.count.into();
                state.summary = bounded_field(entry)?;
            }
            _ => state.push(entry)?,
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
            state.error = result.err().map(|e| bounded_error(e.to_string()));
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
            if self.line.len() + part.len() > MAX_LINE {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn job(name: &str) -> Job {
        Job::new(1, json!(1), name.into(), true, None)
    }

    fn page(job: &Job, offset: usize, limit: usize) -> Value {
        let data = job.page(offset, limit);
        let frame = json!({
            "jsonrpc": "2.0",
            "id": "\0".repeat(4096),
            "result": tool_result(data.clone(), false),
        });
        // Include the textual fallback, escaped ID and newline on the wire.
        assert!(serde_json::to_vec(&frame).unwrap().len() < (192 << 10));
        data
    }

    #[test]
    fn progress_only_advances_and_preserves_equal_position_stats() {
        let mut state = State::default();
        for key in ["scanned", "bytes"] {
            state.last_progress = None;
            let update = |state: &mut State, n, files| {
                state
                    .update_progress(json!({(key):n, "files":files}))
                    .unwrap()
            };
            assert_eq!(update(&mut state, 0, 0), Some(0));
            assert_eq!(update(&mut state, 0, 0), None);
            assert_eq!(update(&mut state, 10, 1), Some(10));
            assert_eq!(update(&mut state, 10, 2), None);
            assert_eq!(update(&mut state, 5, 1), None);
            assert_eq!(state.progress["files"], 2);
            assert_eq!(update(&mut state, 11, 2), Some(11));
        }
    }

    #[test]
    fn large_assemblies_page_all_fragments_in_copy_order() {
        let small = job("rescue_assemble");
        small
            .event(br#"{"bytes":1,"fragments":[{"offset":0,"size":1}]}"#)
            .unwrap();
        assert_eq!(page(&small, 0, 1)["records"][0]["bytes"], 1);

        let large = job("rescue_assemble");
        let ranges: Vec<_> = (0..12_000)
            .map(|i| json!({"offset":u64::MAX-1-i, "size":1}))
            .collect();
        let message = json!({"bytes":ranges.len(), "fragments":ranges, "digest_matched":true});
        large.event(&serde_json::to_vec(&message).unwrap()).unwrap();
        let mut offset = 0;
        loop {
            let response = page(&large, offset, 256);
            let summary = &response["summary"];
            assert_eq!(summary["fragment_count"], ranges.len());
            assert_eq!(summary["digest_matched"], true);
            assert!(summary.get("fragments").is_none());
            for row in response["records"].as_array().unwrap() {
                assert_eq!(row["offset"], (u64::MAX - 1 - offset as u64).to_string());
                offset += 1;
            }
            if response["next_offset"].is_null() {
                break;
            }
            assert_eq!(response["next_offset"], offset);
        }
        assert_eq!(offset, ranges.len());
    }

    #[test]
    fn inspect_limits_repeated_warnings_without_losing_partitions() {
        let job = job("rescue_inspect");
        let layout = json!({
            "partitions": [{"offset": 512}, {"offset": 1024}],
            "warnings": vec!["warning".repeat(20); 4096],
            "sector_size":512,
        });
        job.event(&serde_json::to_vec(&layout).unwrap()).unwrap();
        let data = page(&job, 1, 1);
        assert_eq!(data["records"][0]["offset"], 1024);
        assert_eq!(data["summary"]["sector_size"], 512);
        assert_eq!(data["summary"]["warning_count"], 4096);
        assert_eq!(data["summary"]["warnings_truncated"], true);
        assert_eq!(
            data["summary"]["warnings"].as_array().unwrap().len(),
            MAX_WARNINGS
        );
    }

    #[test]
    fn large_fields_and_rows_cannot_stall_pagination() {
        let job = job("rescue_fs_list");
        let mut state = job.lock();
        state
            .push(json!({"id":u64::MAX, "path":"z".repeat(PAGE_RECORDS)}))
            .unwrap();
        state
            .push(json!("\\".repeat(PAGE_RECORDS / 2 - 1)))
            .unwrap();
        state.push(json!({"id": 3})).unwrap();
        state.summary = bounded_field(json!("\\".repeat(MAX_FIELD / 2 - 1))).unwrap();
        state.progress = state.summary.clone();
        state.error = Some(bounded_error("\0".repeat(4096)));
        drop(state);
        let first = page(&job, 0, 64);
        assert_eq!(first["truncated"], true);
        assert_eq!(first["records"][0]["truncated"], true);
        assert_eq!(first["records"][0]["id"], u64::MAX.to_string());
        assert_eq!(first["next_offset"], 1);
        assert_eq!(page(&job, 1, 64)["next_offset"], 2);
        assert_eq!(page(&job, 2, 64)["records"][0]["id"], 3);
        assert_eq!(
            bounded_field(json!("x".repeat(MAX_FIELD))).unwrap()["truncated"],
            true
        );
        assert!(bounded_error("€".repeat(512)).ends_with('…'));
    }
}
