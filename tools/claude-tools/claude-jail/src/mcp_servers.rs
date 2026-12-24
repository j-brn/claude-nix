//! The check that Claude Code's state file declares only MCP servers the config allows.

use std::io::{ErrorKind, Read};
use std::path::Path;

use serde_json::Value;

use crate::config::Config;
use crate::exit::fatal;

// The jail writes this file, so a session could add a server that later sessions, or Claude Code
// outside the jail, would start.
pub(crate) fn refuse_undeclared_mcp_servers(config: &Config, home: &Path) {
    let path = home.join(".claude.json");
    let text = match host_service::open_regular(&path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return,
        opened => opened.and_then(|mut file| {
            let mut text = String::new();

            file.read_to_string(&mut text)?;

            Ok(text)
        }),
    };
    let state: Value = match text {
        Ok(text) if text.trim().is_empty() => return,
        Ok(text) => serde_json::from_str(&text).map_err(|e| e.to_string()),
        Err(e) => Err(e.to_string()),
    }
    .unwrap_or_else(|e| fatal(&format!("cannot check the MCP servers in {path:?}: {e}.")));
    let mut lists = vec![("at user level".to_owned(), state.get("mcpServers"))];

    match state.get("projects") {
        None => {}
        Some(Value::Object(projects)) => lists.extend(projects.iter().map(|(project, entry)| {
            (
                format!("for the project {project:?}"),
                entry.get("mcpServers"),
            )
        })),
        Some(_) => fatal(&format!("projects in {path:?} is not an object.")),
    }

    for (place, servers) in lists {
        let servers = match servers {
            None => continue,
            Some(Value::Object(servers)) => servers,
            Some(_) => fatal(&format!("mcpServers {place} in {path:?} is not an object.")),
        };

        if let Some(name) = servers.iter().find_map(|(name, server)| {
            (!config
                .allowed_mcp_servers
                .get(name)
                .is_some_and(|allowed| allowed.contains(server)))
            .then_some(name)
        }) {
            fatal(&format!(
                "{path:?} declares the MCP server {name:?} {place}, which the jail's configuration \
                 does not allow; remove it there or declare it in the Nix configuration."
            ));
        }
    }
}
