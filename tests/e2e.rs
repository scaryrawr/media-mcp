//! End-to-end tests that drive the built `media-mcp` binary over stdio with a
//! minimal MCP handshake and check which tools the server advertises for a
//! given configuration. Media generation itself is never exercised (there is
//! no backend); what these pin down is tool registration as a function of the
//! environment the server is launched with.

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};

/// Generous bound: the server answers the handshake in milliseconds, but a
/// hung child should fail the test instead of hanging CI.
const TIMEOUT: Duration = Duration::from_secs(20);

/// A spawned server plus the stdio pipes used to speak MCP to it.
struct Session {
    child: Child,
    stdin: tokio::process::ChildStdin,
    stdout: BufReader<tokio::process::ChildStdout>,
    /// Empty directory the child runs in, removed when the session ends.
    cwd: PathBuf,
    next_id: i64,
}

/// A unique empty directory used as the child's working directory, so the
/// server can never pick up a stray `.env` from the test checkout and leak
/// configuration into an otherwise hermetic environment.
fn isolated_cwd() -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "media-mcp-e2e-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).expect("could not create isolated working directory");
    dir
}

impl Session {
    /// Spawn the server with a hermetic environment plus the given variables,
    /// so tests never observe whatever the calling shell happens to export.
    async fn spawn(configured: &[(&str, &str)]) -> Self {
        let cwd = isolated_cwd();
        // Keep the exact same black-box contract tests usable by rewrites.
        let binary = std::env::var_os("MEDIA_MCP_TEST_BIN")
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_media-mcp").into());
        let mut command = Command::new(binary);
        command
            .env_clear()
            .current_dir(&cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (key, value) in configured {
            command.env(key, value);
        }
        let mut child = command.spawn().expect("could not spawn media-mcp");
        let stdin = child.stdin.take().expect("stdin was piped");
        let stdout = BufReader::new(child.stdout.take().expect("stdout was piped"));
        Session {
            child,
            stdin,
            stdout,
            cwd,
            next_id: 0,
        }
    }

    /// Perform the initialize handshake so the server accepts requests.
    async fn initialize(&mut self) {
        let response = self
            .request(
                "initialize",
                json!({
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": {"name": "media-mcp-e2e", "version": "0.0.0"},
                }),
            )
            .await;
        assert!(
            response.get("error").is_none(),
            "initialize failed: {response}"
        );
        self.notify("notifications/initialized").await;
    }

    /// The tools the server currently advertises.
    async fn list_tools(&mut self) -> Vec<Value> {
        let response = self.request("tools/list", json!({})).await;
        assert!(
            response.get("error").is_none(),
            "tools/list failed: {response}"
        );
        response["result"]["tools"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": self.next_id,
            "method": method,
            "params": params,
        }))
        .await;
        self.read_response(self.next_id).await
    }

    async fn notify(&mut self, method: &str) {
        self.send(&json!({"jsonrpc": "2.0", "method": method}))
            .await;
    }

    async fn send(&mut self, message: &Value) {
        let mut line = serde_json::to_string(message).expect("message is serializable");
        line.push('\n');
        self.stdin
            .write_all(line.as_bytes())
            .await
            .expect("write to server stdin");
        self.stdin.flush().await.expect("flush server stdin");
    }

    /// Read newline-delimited JSON until the response to this id arrives,
    /// skipping any notifications the server emits meanwhile.
    async fn read_response(&mut self, id: i64) -> Value {
        tokio::time::timeout(TIMEOUT, async {
            loop {
                let mut line = String::new();
                let read = self
                    .stdout
                    .read_line(&mut line)
                    .await
                    .expect("read server stdout");
                assert!(read > 0, "server closed stdout before answering");
                let message: Value =
                    serde_json::from_str(line.trim()).expect("server wrote valid JSON");
                if message.get("id").and_then(Value::as_i64) == Some(id) {
                    return message;
                }
            }
        })
        .await
        .expect("timed out waiting for a server response")
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
        let _ = std::fs::remove_dir(&self.cwd);
    }
}

fn tool_names(tools: &[Value]) -> Vec<String> {
    let mut names: Vec<String> = tools
        .iter()
        .map(|tool| tool["name"].as_str().expect("tool has a name").to_string())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn image_model_configured_registers_both_image_tools() {
    let mut server = Session::spawn(&[
        ("BASE_URL", "http://127.0.0.1:9/v1"),
        ("IMAGE_MODEL", "test-model"),
    ])
    .await;
    server.initialize().await;

    let names = tool_names(&server.list_tools().await);
    assert_eq!(names, ["edit_image", "generate_image"]);
}

#[tokio::test]
async fn missing_image_model_registers_no_tools() {
    let mut server = Session::spawn(&[("BASE_URL", "http://127.0.0.1:9/v1")]).await;
    server.initialize().await;

    assert!(server.list_tools().await.is_empty());
}

#[tokio::test]
async fn blank_image_model_registers_no_tools() {
    let mut server =
        Session::spawn(&[("BASE_URL", "http://127.0.0.1:9/v1"), ("IMAGE_MODEL", "  ")]).await;
    server.initialize().await;

    assert!(server.list_tools().await.is_empty());
}

#[tokio::test]
async fn tts_model_configured_registers_the_speech_tool() {
    let mut server = Session::spawn(&[
        ("BASE_URL", "http://127.0.0.1:9/v1"),
        ("TTS_MODEL", "test-tts-model"),
    ])
    .await;
    server.initialize().await;

    let names = tool_names(&server.list_tools().await);
    assert_eq!(names, ["generate_speech"]);
}

#[tokio::test]
async fn stt_model_configured_registers_the_transcription_tool() {
    let mut server = Session::spawn(&[
        ("BASE_URL", "http://127.0.0.1:9/v1"),
        ("STT_MODEL", "test-stt-model"),
    ])
    .await;
    server.initialize().await;

    let names = tool_names(&server.list_tools().await);
    assert_eq!(names, ["transcribe_audio"]);
}

#[tokio::test]
async fn svg_model_configured_registers_the_svg_tool() {
    let mut server = Session::spawn(&[
        ("BASE_URL", "http://127.0.0.1:9/v1"),
        ("SVG_MODEL", "Unlimited-SVG"),
    ])
    .await;
    server.initialize().await;

    let names = tool_names(&server.list_tools().await);
    assert_eq!(names, ["image_to_svg"]);
}

#[tokio::test]
async fn missing_svg_model_registers_no_svg_tools() {
    let mut server = Session::spawn(&[("BASE_URL", "http://127.0.0.1:9/v1")]).await;
    server.initialize().await;

    assert!(server.list_tools().await.is_empty());
}

#[tokio::test]
async fn blank_svg_model_registers_no_svg_tools() {
    let mut server =
        Session::spawn(&[("BASE_URL", "http://127.0.0.1:9/v1"), ("SVG_MODEL", "  ")]).await;
    server.initialize().await;

    assert!(server.list_tools().await.is_empty());
}

#[tokio::test]
async fn all_models_configured_registers_every_tool() {
    let mut server = Session::spawn(&[
        ("BASE_URL", "http://127.0.0.1:9/v1"),
        ("IMAGE_MODEL", "test-model"),
        ("TTS_MODEL", "test-tts-model"),
        ("STT_MODEL", "test-stt-model"),
        ("SVG_MODEL", "Unlimited-SVG"),
    ])
    .await;
    server.initialize().await;

    let names = tool_names(&server.list_tools().await);
    assert_eq!(
        names,
        [
            "edit_image",
            "generate_image",
            "generate_speech",
            "image_to_svg",
            "transcribe_audio"
        ]
    );
}

#[tokio::test]
async fn blank_tts_model_registers_no_tts_tools() {
    let mut server = Session::spawn(&[
        ("BASE_URL", "http://127.0.0.1:9/v1"),
        ("IMAGE_MODEL", "test-model"),
        ("TTS_MODEL", "  "),
    ])
    .await;
    server.initialize().await;

    let names = tool_names(&server.list_tools().await);
    assert_eq!(names, ["edit_image", "generate_image"]);
}

#[tokio::test]
async fn blank_stt_model_registers_no_stt_tools() {
    let mut server = Session::spawn(&[
        ("BASE_URL", "http://127.0.0.1:9/v1"),
        ("IMAGE_MODEL", "test-model"),
        ("STT_MODEL", "  "),
    ])
    .await;
    server.initialize().await;

    let names = tool_names(&server.list_tools().await);
    assert_eq!(names, ["edit_image", "generate_image"]);
}
