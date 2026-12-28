//! Live round trip: spawn the real server binary and speak JSON-RPC over its stdin/stdout.
//!
//! Covers `initialize`, `tools/list`, one path-tool call inside the working root (must succeed) and
//! one outside it (must be refused with the single refusal message). Reads time out, so a hung
//! server fails the test instead of hanging it.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

const READ_TIMEOUT: Duration = Duration::from_secs(60);

struct Server {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    next_id: u64,
}

impl Server {
    fn spawn(root: &std::path::Path) -> Server {
        let mut child = Command::new(env!("CARGO_BIN_EXE_windjammer-mcp"))
            .arg("stdio")
            .env("WJ_MCP_ROOT", root)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn windjammer-mcp");
        let stdin = child.stdin.take().expect("child stdin");
        let stdout = child.stdout.take().expect("child stdout");
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Server { child, stdin, lines, next_id: 1 }
    }

    /// Send one request and return the response with the matching id.
    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let req = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        writeln!(self.stdin, "{}", req).expect("write request");
        self.stdin.flush().expect("flush request");
        loop {
            let line = self
                .lines
                .recv_timeout(READ_TIMEOUT)
                .unwrap_or_else(|_| panic!("no response to {} within {:?}", method, READ_TIMEOUT));
            let v: Value = serde_json::from_str(&line).expect("response is JSON");
            if v["id"] == json!(id) {
                return v;
            }
        }
    }

    fn call(&mut self, name: &str, arguments: Value) -> Value {
        self.request("tools/call", json!({ "name": name, "arguments": arguments }))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn stdio_round_trip_inside_and_outside_the_root() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().canonicalize().expect("canonical root");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/main.wj"), "fn main() {}\n").unwrap();

    // A file that exists but lives outside the root.
    let other = tempfile::tempdir().expect("second tempdir");
    let outside = other.path().canonicalize().unwrap().join("secret.wj");
    std::fs::write(&outside, "fn main() {}\n").unwrap();

    let mut server = Server::spawn(&root);

    let init = server.request(
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "round-trip-test", "version": "0.0.0" }
        }),
    );
    assert!(init["error"].is_null(), "initialize failed: {}", init);
    assert_eq!(init["result"]["serverInfo"]["name"], "windjammer-mcp");

    let list = server.request("tools/list", json!({}));
    assert!(list["error"].is_null(), "tools/list failed: {}", list);
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    for want in ["check_code", "run_code", "test_code"] {
        assert!(names.contains(&want), "tools/list lacks {}: {:?}", want, names);
    }

    // Inside the root: succeeds.
    let ok = server.call("check_code", json!({ "path": "src/main.wj" }));
    assert!(ok["error"].is_null(), "in-root call was refused: {}", ok);
    assert_eq!(ok["result"]["isError"], json!(false), "in-root call failed: {}", ok);

    // Outside the root: refused with the single refusal message.
    let outside_str = outside.to_str().unwrap();
    let refused = server.call("check_code", json!({ "path": outside_str }));
    assert!(refused["result"].is_null(), "outside call returned a result: {}", refused);
    assert_eq!(
        refused["error"]["message"],
        json!(format!("{} is not available inside the working root", outside_str)),
    );
}
