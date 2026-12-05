//! The real exe can enter the bridge without opening a window or accessing a mail profile.
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::time::Duration;

fn bridge() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_mdmail"));
    cmd.env("MDMAIL_PROFILE", "test-ai-bridge").env_remove("MDMAIL_MCP_TOKEN")
        .env("MDMAIL_DEMO", "mockups").env("MDMAIL_AUTOMATION", "0");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd
}

#[test]
fn bridge_subcommand_speaks_json_rpc_on_piped_stdio() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let token = "af".repeat(24);
    listener.set_nonblocking(true).unwrap();
    // Refuse before opening a socket, including when the old argument supplies the token.
    for args in [vec!["--ai-mcp-bridge", &port], vec!["--ai-mcp-bridge", &port, &token]] {
        let result = bridge().args(args).stdin(Stdio::null()).output().unwrap();
        assert!(!result.status.success());
        assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    }
    // The mock listener verifies the wire protocol's token. Unit tests exercise the real
    // in-process server's authentication and tool gating.
    let expected = token.clone();
    let ready = std::thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut s = loop {
            match listener.accept() {
                Ok((s, _)) => break s,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && std::time::Instant::now() < deadline =>
                    std::thread::sleep(Duration::from_millis(20)),
                Err(e) => panic!("The executable did not connect to its MCP server: {e}"),
            }
        };
        // Windows can inherit the listener's nonblocking mode on accept.
        s.set_nonblocking(false).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut line = String::new();
        BufReader::new(&s).read_line(&mut line).unwrap();
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["token"], expected);
        assert_eq!(v["rpc"]["method"], "tools/list");
        writeln!(s, "{}", json!({"jsonrpc": "2.0", "id": 1, "result": {"tools": []}})).unwrap();
    });
    let mut child = bridge().args(["--ai-mcp-bridge", &port]).env("MDMAIL_MCP_TOKEN", &token)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    writeln!(child.stdin.take().unwrap(), "{}", json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).unwrap();
    ready.join().unwrap();
    let response = child.wait_with_output().unwrap();
    assert!(response.status.success(), "{}", String::from_utf8_lossy(&response.stderr));
    assert_eq!(serde_json::from_slice::<Value>(&response.stdout).unwrap()["result"], json!({"tools": []}));
}
