//! Async wrapper over the blocking IPC client. The GUI talks to the daemon
//! only through this; it never opens the device (AGENTS.md).

use sd_config::ipc::IpcClient;
use sd_config::Paths;
use sd_proto::ipc::{IpcRequest, IpcResponse};

pub async fn call(req: IpcRequest) -> Result<IpcResponse, String> {
    tokio::task::spawn_blocking(move || {
        let mut c = IpcClient::connect(&Paths::from_env())
            .map_err(|e| format!("daemon not reachable: {e}"))?;
        match c.request(&req).map_err(|e| e.to_string())? {
            IpcResponse::Error { message } => Err(message),
            r => Ok(r),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}
