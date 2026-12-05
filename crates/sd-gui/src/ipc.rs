//! Async wrapper over the blocking IPC client. The GUI talks to the daemon
//! only through this; it never opens the device (AGENTS.md).

use sd_config::ipc::IpcClient;
use sd_config::Paths;
use sd_proto::ipc::{IpcRequest, IpcResponse};

/// The deck the GUI is editing (`None` = the daemon's default deck). Every
/// request goes to it, wrapped in `ForDeck`.
static DECK: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

pub fn set_deck(id: Option<String>) {
    *DECK.lock().unwrap_or_else(|p| p.into_inner()) = id;
}

pub fn deck() -> Option<String> {
    DECK.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

/// `req` aimed at `deck` (requests that name their own deck go as they are).
pub fn for_deck(req: IpcRequest, deck: Option<String>) -> IpcRequest {
    match (deck, &req) {
        (
            _,
            IpcRequest::ListDecks | IpcRequest::RenameDeck { .. } | IpcRequest::ForgetDeck { .. },
        )
        | (None, _) => req,
        (Some(deck), _) => IpcRequest::ForDeck {
            deck,
            request: Box::new(req),
        },
    }
}

pub async fn call(req: IpcRequest) -> Result<IpcResponse, String> {
    let req = for_deck(req, deck());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_aimed_at_the_chosen_deck() {
        assert_eq!(for_deck(IpcRequest::Status, None), IpcRequest::Status);
        assert_eq!(
            for_deck(IpcRequest::Status, Some("A".into())),
            IpcRequest::ForDeck {
                deck: "A".into(),
                request: Box::new(IpcRequest::Status)
            }
        );
        assert_eq!(
            for_deck(IpcRequest::ListDecks, Some("A".into())),
            IpcRequest::ListDecks
        );
    }
}
