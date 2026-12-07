//! Connection ticket signed by the Core (the website issues it after a Steam
//! sign-in). The client only forwards it: the server verifies it and records
//! the account beside the replay. Without a ticket the player stays
//! unverified (casual play works the same).
//!
//! Sources, first found wins: `--ticket <file or JSON>`, the environment
//! variable `PROJET_S_TICKET` (file or JSON), then `ticket.json` in the
//! configuration folder.

use std::path::Path;
use std::sync::OnceLock;

static ARG: OnceLock<String> = OnceLock::new();

pub fn set_from_args(args: &[String]) {
    if let Some(i) = args.iter().position(|a| a == "--ticket")
        && let Some(v) = args.get(i + 1)
    {
        let _ = ARG.set(v.clone());
    }
}

pub fn load() -> Option<String> {
    let raw = ARG
        .get()
        .cloned()
        .or_else(|| {
            std::env::var("PROJET_S_TICKET")
                .ok()
                .filter(|v| !v.is_empty())
        })
        .or_else(|| {
            let p = crate::settings::config_dir().join("ticket.json");
            p.is_file().then(|| p.to_string_lossy().into_owned())
        })?;
    resolve(&raw)
}

/// Inline JSON is kept as is; anything else is read as a file path. Tickets
/// longer than the protocol limit are dropped (the server would refuse them).
pub fn resolve(raw: &str) -> Option<String> {
    let t = raw.trim();
    let json = if t.starts_with('{') {
        t.to_string()
    } else {
        match std::fs::read_to_string(Path::new(t)) {
            Ok(s) => s.trim().to_string(),
            Err(e) => {
                tracing::warn!("ticket illisible ({t}) : {e}");
                return None;
            }
        }
    };
    if json.len() > ps_sim_net::proto::TICKET_MAX || !json.starts_with('{') {
        tracing::warn!("ticket ignoré : format ou taille invalide");
        return None;
    }
    Some(json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_and_file_tickets() {
        assert_eq!(resolve(" {\"a\":1} ").as_deref(), Some("{\"a\":1}"));
        let p = std::env::temp_dir().join(format!("ps-ticket-{}.json", std::process::id()));
        std::fs::write(&p, "{\"b\":2}\n").unwrap();
        assert_eq!(resolve(p.to_str().unwrap()).as_deref(), Some("{\"b\":2}"));
        std::fs::write(&p, "pas un ticket").unwrap();
        assert_eq!(resolve(p.to_str().unwrap()), None);
        let _ = std::fs::remove_file(&p);
        assert_eq!(resolve(&format!("{{{}}}", "x".repeat(4000))), None);
        assert_eq!(resolve("/chemin/absent.json"), None);
    }
}
