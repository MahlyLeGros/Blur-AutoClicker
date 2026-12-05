//! Anti-cheat guard: macros refuse to record or play while a game with an
//! anti-cheat, or an anti-cheat service, is running. Using input automation in
//! those games can get an account banned.
//!
//! The list lives in a plain text file the user can edit. This is a basic
//! safety net, not a guarantee: a game missing from the list is not "safe".

use std::collections::HashSet;

pub const BLOCKLIST_FILE_NAME: &str = "macro-blocklist.txt";

/// Executable names, lower case. Games first, then anti-cheat services.
pub const DEFAULT_BLOCKLIST: &[&str] = &[
    // Riot Vanguard
    "valorant-win64-shipping.exe",
    "league of legends.exe",
    // Epic / Easy Anti-Cheat / BattlEye titles
    "fortniteclient-win64-shipping.exe",
    "fortniteclient-win64-shipping_eac_eos.exe",
    "fortniteclient-win64-shipping_be.exe",
    "r5apex.exe",
    "r5apex_dx12.exe",
    "rainbowsix.exe",
    "rainbowsix_be.exe",
    "tslgame.exe",
    "escapefromtarkov.exe",
    "rustclient.exe",
    "deadbydaylight-win64-shipping.exe",
    "marvel-win64-shipping.exe",
    "dayz_x64.exe",
    "gta5.exe",
    "gta5_enhanced.exe",
    "discovery.exe",
    "deltaforceclient-win64-shipping.exe",
    // Other competitive titles with their own anti-cheat
    "cs2.exe",
    "cod.exe",
    "overwatch.exe",
    "destiny2.exe",
    "fc25.exe",
    "fc26.exe",
    // Anti-cheat services (run while a protected game runs)
    "vgc.exe",
    "easyanticheat.exe",
    "easyanticheat_eos.exe",
    "beservice.exe",
    "beservice_x64.exe",
    "sguard64.exe",
];

/// The text written to the blocklist file the first time it is needed.
pub fn default_blocklist_file() -> String {
    let mut out = String::from(
        "# Blur AutoClicker macro blocklist\n\
         # Macros will not record or play while one of these programs runs.\n\
         # One executable name per line (as shown in Task Manager > Details).\n\
         # Lines starting with # are ignored. Delete a line to allow that program.\n\n",
    );
    for name in DEFAULT_BLOCKLIST {
        out.push_str(name);
        out.push('\n');
    }
    out
}

pub fn normalize_name(name: &str) -> String {
    name.trim().trim_matches('"').to_lowercase()
}

/// Parses the blocklist file. Blank lines and `#` comments are skipped.
pub fn parse_blocklist(body: &str) -> HashSet<String> {
    body.lines()
        .map(|l| l.split('#').next().unwrap_or(""))
        .map(normalize_name)
        .filter(|l| !l.is_empty())
        .collect()
}

/// Returns the first blocked program found, if any.
pub fn find_blocked<'a, I>(blocklist: &HashSet<String>, running: I) -> Option<String>
where
    I: IntoIterator<Item = &'a str>,
{
    running
        .into_iter()
        .map(normalize_name)
        .find(|name| blocklist.contains(name))
}

pub fn blocked_message(program: &str) -> String {
    format!(
        "Macros are disabled while {program} is running: it uses an anti-cheat and \
         automated input could get your account banned."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_file_parses_back_to_default_list() {
        let parsed = parse_blocklist(&default_blocklist_file());
        assert_eq!(parsed.len(), DEFAULT_BLOCKLIST.len());
        for name in DEFAULT_BLOCKLIST {
            assert!(parsed.contains(*name), "{name}");
            assert_eq!(*name, name.to_lowercase(), "defaults must be lower case");
        }
    }

    #[test]
    fn comments_blank_lines_and_case_are_handled() {
        let list = parse_blocklist("# hi\n\n  MyGame.EXE  # trailing\n\"Other.exe\"\n");
        assert!(list.contains("mygame.exe"));
        assert!(list.contains("other.exe"));
        assert_eq!(list.len(), 2);
    }

    #[test]
    fn finds_running_blocked_program() {
        let list = parse_blocklist("valorant-win64-shipping.exe\nbeservice.exe\n");
        let running = ["explorer.exe", "BEService.exe", "chrome.exe"];
        assert_eq!(
            find_blocked(&list, running.iter().copied()),
            Some("beservice.exe".to_string())
        );
        assert_eq!(find_blocked(&list, ["notepad.exe"].iter().copied()), None);
    }
}
