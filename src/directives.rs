#[derive(Debug, Clone, Copy)]
pub(crate) struct Directive {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub description: &'static str,
}

impl Directive {
    pub fn matches(&self, input: &str) -> bool {
        input == self.name || self.aliases.contains(&input)
    }
}

pub(crate) const HELP: Directive = Directive {
    name: "help",
    aliases: &["h"],
    description: "show available commands",
};

pub(crate) const LOG: Directive = Directive {
    name: "log",
    aliases: &["logs"],
    description: "show log status; `:log on|off` or `:log <level>`",
};

pub(crate) const QUIT: Directive = Directive {
    name: "quit",
    aliases: &["q", "exit"],
    description: "exit (or Ctrl-D)",
};

pub(crate) const VARS: Directive = Directive {
    name: "vars",
    aliases: &[],
    description: "list variables in scope",
};

pub(crate) const CLEAR_VARS: Directive = Directive {
    name: "clear_vars",
    aliases: &[],
    description: "clear all variables in scope",
};

pub(crate) const HISTORY: Directive = Directive {
    name: "history",
    aliases: &[],
    description: "show command history",
};

pub(crate) const CLEAR_HISTORY: Directive = Directive {
    name: "clear_history",
    aliases: &[],
    description: "clear in-memory and saved history",
};

pub(crate) const ALL: &[Directive] = &[HELP, LOG, VARS, CLEAR_VARS, HISTORY, CLEAR_HISTORY, QUIT];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_canonical_name() {
        assert!(HELP.matches("help"));
        assert!(QUIT.matches("quit"));
    }

    #[test]
    fn matches_aliases() {
        assert!(HELP.matches("h"));
        assert!(QUIT.matches("q"));
        assert!(QUIT.matches("exit"));
    }

    #[test]
    fn does_not_match_unrelated() {
        assert!(!HELP.matches("quit"));
        assert!(!QUIT.matches("help"));
        assert!(!HELP.matches(""));
        assert!(!HELP.matches("HELP"));
    }

    #[test]
    fn all_lists_each_directive_once() {
        assert_eq!(ALL.len(), 7);
        assert!(ALL.iter().any(|d| d.name == "help"));
        assert!(ALL.iter().any(|d| d.name == "log"));
        assert!(ALL.iter().any(|d| d.name == "quit"));
    }
}
