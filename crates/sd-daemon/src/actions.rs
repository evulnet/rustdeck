//! Press actions. Only ever invoked for a physical key press or the local
//! GUI's "Test action" (both arrive over trusted paths, never the LAN API).
//!
//! Network-supplied tile state is interpolated into HTTP *bodies* only, never
//! into URLs, headers or command lines.

use std::process::Stdio;
use std::time::{Duration, Instant};

use sd_proto::ipc::ActionOutcome;
use sd_proto::{Action, HttpMethod, TileState};
use tokio::io::AsyncReadExt;

const OUTPUT_CAP: usize = 4096;

/// Replace `{{tile.<field>}}` with the state's value (empty if unset).
pub fn interpolate(template: &str, state: &TileState) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find("}}") {
            Some(end) => {
                let name = after[..end].trim();
                match name.strip_prefix("tile.") {
                    Some(field) => out.push_str(&state.field(field).unwrap_or_default()),
                    None => out.push_str(&rest[start..start + 2 + end + 2]),
                }
                rest = &after[end + 2..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

fn cap(mut s: String) -> String {
    if s.len() > OUTPUT_CAP {
        let mut cut = OUTPUT_CAP;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
        s.push_str("\n…(truncated)");
    }
    s
}

pub async fn run(action: &Action, state: &TileState, http: &reqwest::Client) -> ActionOutcome {
    let started = Instant::now();
    let mut o = match action {
        Action::Command {
            argv,
            shell,
            cwd,
            env,
            timeout_secs,
        } => {
            run_command(
                argv,
                *shell,
                cwd.as_deref(),
                env,
                Duration::from_secs(*timeout_secs),
            )
            .await
        }
        Action::Http {
            method,
            url,
            headers,
            body,
            timeout_secs,
        } => {
            let body = body.as_deref().map(|b| interpolate(b, state));
            run_http(
                http,
                *method,
                url,
                headers,
                body,
                Duration::from_secs(*timeout_secs),
            )
            .await
        }
        Action::Open { target } => {
            run_command(
                &opener(target.trim()),
                false,
                None,
                &Default::default(),
                Duration::from_secs(10),
            )
            .await
        }
        // The daemon handles these itself (see `Daemon::builtin_action`).
        Action::Page { .. }
        | Action::Back
        | Action::Brightness { .. }
        | Action::Sequence { .. }
        | Action::Wait { .. } => fail("built-in action reached the runner"),
    };
    o.duration_ms = started.elapsed().as_millis() as u64;
    o
}

/// The OS's "open with the default app" for a URL or path, as argv.
fn opener(target: &str) -> Vec<String> {
    let t = target.to_string();
    if cfg!(windows) {
        // Unlike `explorer`, exits 0 on success; unlike `cmd /c start`, no shell.
        vec!["rundll32".into(), "url.dll,FileProtocolHandler".into(), t]
    } else if cfg!(target_os = "macos") {
        vec!["open".into(), t]
    } else {
        vec!["xdg-open".into(), t]
    }
}

fn fail(summary: impl Into<String>) -> ActionOutcome {
    ActionOutcome {
        ok: false,
        summary: summary.into(),
        exit_code: None,
        http_status: None,
        output: String::new(),
        duration_ms: 0,
    }
}

async fn run_command(
    argv: &[String],
    shell: bool,
    cwd: Option<&std::path::Path>,
    env: &std::collections::BTreeMap<String, String>,
    timeout: Duration,
) -> ActionOutcome {
    let cap_bytes = OUTPUT_CAP * 4;
    match spawn_captured(argv, shell, cwd, env, timeout, cap_bytes, false).await {
        Err(e) => fail(e),
        Ok((status, out, err)) => {
            let mut output = String::from_utf8_lossy(&out).into_owned();
            if !err.is_empty() {
                output.push_str(&String::from_utf8_lossy(&err));
            }
            ActionOutcome {
                ok: status.success(),
                summary: format!("exited with {status}"),
                exit_code: status.code(),
                http_status: None,
                output: cap(output),
                duration_ms: 0,
            }
        }
    }
}

/// Run `argv` (through `sh -c` / `cmd /C` when `shell`), reading at most
/// `cap_bytes` of stdout and of stderr; killed after `timeout`.
/// `hide_console`: on Windows, give a console program no window (sources
/// run every few seconds from the tray, which has no console to share).
pub async fn spawn_captured(
    argv: &[String],
    shell: bool,
    cwd: Option<&std::path::Path>,
    env: &std::collections::BTreeMap<String, String>,
    timeout: Duration,
    cap_bytes: usize,
    hide_console: bool,
) -> Result<(std::process::ExitStatus, Vec<u8>, Vec<u8>), String> {
    let mut cmd = if shell {
        let line = argv.join(" ");
        if cfg!(windows) {
            let mut c = tokio::process::Command::new("cmd");
            c.arg("/C").arg(line);
            c
        } else {
            let mut c = tokio::process::Command::new("sh");
            c.arg("-c").arg(line);
            c
        }
    } else {
        let Some((prog, args)) = argv.split_first() else {
            return Err("empty argv".into());
        };
        let mut c = tokio::process::Command::new(prog);
        c.args(args);
        c
    };
    if let Some(d) = cwd {
        cmd.current_dir(d);
    }
    #[cfg(windows)]
    if hide_console {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = hide_console;
    cmd.envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|e| {
        format!(
            "could not start {:?}: {e}",
            argv.first().map(String::as_str).unwrap_or("")
        )
    })?;
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let collect = async {
        let mut a = Vec::new();
        let mut b = Vec::new();
        let ra = async {
            if let Some(s) = stdout.as_mut() {
                let _ = s.take(cap_bytes as u64).read_to_end(&mut a).await;
            }
        };
        let rb = async {
            if let Some(s) = stderr.as_mut() {
                let _ = s.take(cap_bytes as u64).read_to_end(&mut b).await;
            }
        };
        tokio::join!(ra, rb);
        let status = child.wait().await;
        (status, a, b)
    };
    match tokio::time::timeout(timeout, collect).await {
        Err(_) => Err(format!("timed out after {}s (killed)", timeout.as_secs())),
        Ok((Err(e), _, _)) => Err(format!("wait failed: {e}")),
        Ok((Ok(status), out, err)) => Ok((status, out, err)),
    }
}

async fn run_http(
    client: &reqwest::Client,
    method: HttpMethod,
    url: &str,
    headers: &std::collections::BTreeMap<String, String>,
    body: Option<String>,
    timeout: Duration,
) -> ActionOutcome {
    let m = match method {
        HttpMethod::Get => reqwest::Method::GET,
        HttpMethod::Post => reqwest::Method::POST,
        HttpMethod::Put => reqwest::Method::PUT,
        HttpMethod::Delete => reqwest::Method::DELETE,
    };
    let mut req = client.request(m, url).timeout(timeout);
    for (k, v) in headers {
        req = req.header(k, v);
    }
    if let Some(b) = body {
        req = req.body(b);
    }
    match req.send().await {
        Err(e) => fail(format!("{method} {url}: {e}")),
        Ok(resp) => {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            ActionOutcome {
                ok: status.is_success(),
                summary: format!("{method} {url} -> {status}"),
                exit_code: None,
                http_status: Some(status.as_u16()),
                output: cap(text),
                duration_ms: 0,
            }
        }
    }
}

/// Shared client for HTTP actions; installs the ring crypto provider once.
pub fn http_client() -> reqwest::Client {
    // ring's provider is marked deprecated only for lacking post-quantum key
    // exchange; it builds with just a C compiler on every OS (aws-lc needs more).
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .user_agent(concat!("rustdeck/", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
        .expect("build http client")
}

#[cfg(test)]
mod tests {
    use super::*;
    use sd_proto::Line;

    #[test]
    fn interpolates_known_fields_only() {
        let s = TileState {
            title: Some("NAS".into()),
            progress: Some(0.5),
            lines: vec![Line {
                text: "ok".into(),
                color: None,
            }],
            ..Default::default()
        };
        assert_eq!(
            interpolate("{{tile.title}} {{ tile.progress }} {{tile.lines.0}}", &s),
            "NAS 0.5 ok"
        );
        assert_eq!(interpolate("x{{tile.nope}}y", &s), "xy");
        assert_eq!(
            interpolate("{{other}} {{tile.title", &s),
            "{{other}} {{tile.title"
        );
        assert_eq!(interpolate("no vars", &s), "no vars");
    }

    #[test]
    fn caps_long_output_on_char_boundary() {
        let s = cap("é".repeat(OUTPUT_CAP));
        assert!(s.ends_with("(truncated)"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn command_success_failure_and_timeout() {
        let http = http_client();
        let st = TileState::default();
        let cmd = |argv: &[&str], shell, t| Action::Command {
            argv: argv.iter().map(|s| s.to_string()).collect(),
            shell,
            cwd: None,
            env: [("RD_TEST".to_string(), "v".to_string())].into(),
            timeout_secs: t,
        };
        let o = run(&cmd(&["sh", "-c", "echo $RD_TEST"], false, 5), &st, &http).await;
        assert!(o.ok && o.output.trim() == "v", "{o:?}");
        let o = run(&cmd(&["exit 3"], true, 5), &st, &http).await;
        assert_eq!((o.ok, o.exit_code), (false, Some(3)));
        let o = run(&cmd(&["sleep", "5"], false, 1), &st, &http).await;
        assert!(!o.ok && o.summary.contains("timed out"), "{o:?}");
        let o = run(&cmd(&["/nonexistent/prog"], false, 1), &st, &http).await;
        assert!(!o.ok && o.summary.contains("could not start"));
    }
}
