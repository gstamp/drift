use super::*;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn parse_argument_list(text: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut started = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            '\\' if quoted && chars.peek() == Some(&'"') => {
                current.push(chars.next().unwrap_or('"'));
                started = true;
            }
            ch if ch.is_whitespace() && !quoted => {
                if started {
                    args.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            _ => {
                current.push(ch);
                started = true;
            }
        }
    }
    if started {
        args.push(current);
    }
    args
}

impl Drift {
    pub(super) fn add_shell_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.shell_action_name.text().trim().to_string();
        let program = self.shell_action_program.text().trim().to_string();
        if name.is_empty() || program.is_empty() {
            self.chrome.status_message =
                Some("Enter a name and program path for the saved command".into());
            cx.notify();
            return;
        }
        let mut id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64;
        while self
            .settings
            .shell_actions
            .iter()
            .any(|action| action.id == id)
        {
            id = id.wrapping_add(1);
        }
        self.settings.shell_actions.push(config::ShellAction {
            id,
            name,
            program,
            args: parse_argument_list(self.shell_action_args.text()),
        });
        self.save_settings();
        self.shell_action_name.reset_text();
        self.shell_action_program.reset_text();
        self.shell_action_args.reset_text();
        self.shell_action_name
            .input
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.shell_action_program
            .input
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.shell_action_args
            .input
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.chrome.status_message = Some("Saved command added to the file menu".into());
        cx.notify();
    }

    pub(super) fn remove_shell_action(&mut self, id: u64, cx: &mut Context<Self>) {
        self.settings.shell_actions.retain(|action| action.id != id);
        self.save_settings();
        cx.notify();
    }

    pub(super) fn run_shell_action(&mut self, id: u64, cx: &mut Context<Self>) {
        if self
            .panels
            .get(&self.active)
            .and_then(|panel| panel.current_path.as_deref())
            .is_some_and(fs::is_recycle_bin_path)
        {
            self.chrome.status_message =
                Some("Saved commands cannot run on virtual Recycle Bin entries".into());
            cx.notify();
            return;
        }
        let Some(action) = self
            .settings
            .shell_actions
            .iter()
            .find(|action| action.id == id)
            .cloned()
        else {
            return;
        };
        let selected = self.panel_selected_rows(self.active);
        let paths: Vec<PathBuf> = selected.into_iter().map(|(path, _)| path).collect();
        let Some(folder) = self.panel_directory(self.active) else {
            self.chrome.status_message =
                Some("Open a folder before running a saved command".into());
            cx.notify();
            return;
        };
        let mut command = Command::new(&action.program);
        command.current_dir(&folder);
        for arg in &action.args {
            match arg.as_str() {
                "{paths}" => {
                    command.args(&paths);
                }
                "{path}" => {
                    if let Some(path) = paths.first() {
                        command.arg(path);
                    }
                }
                "{folder}" => {
                    command.arg(&folder);
                }
                _ => {
                    command.arg(arg);
                }
            }
        }
        match command.spawn() {
            Ok(_) => self.chrome.status_message = Some(format!("Ran {}", action.name)),
            Err(error) => {
                self.chrome.status_message = Some(format!("Could not run {}: {error}", action.name))
            }
        }
        cx.notify();
    }
}
