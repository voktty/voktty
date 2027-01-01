use std::sync::{Mutex, Weak};

pub(super) enum Interaction {
    Background,
    Interactive,
    Bootstrap(Weak<BootstrapAuth>),
}

#[derive(Default)]
pub(super) struct BootstrapAuth(Mutex<Answers>);

#[derive(Default)]
struct Answers {
    cancelled: bool,
    key: Option<(String, String)>,
    reusable: bool,
}

impl BootstrapAuth {
    pub(super) fn next_process(&self) {
        if let Ok(mut answers) = self.0.lock() {
            answers.reusable = true;
        }
    }

    fn answer(
        &self,
        message: &str,
        confirm: bool,
        prompt: impl FnOnce() -> Option<String>,
    ) -> Option<String> {
        let mut answers = self.0.lock().ok()?;
        if answers.cancelled {
            return None;
        }
        let key = !confirm
            && message.starts_with("Enter passphrase for key '")
            && message.trim_end().ends_with("':");
        if key && answers.reusable {
            if let Some((previous, value)) = &answers.key {
                if previous == message {
                    let value = value.clone();
                    answers.reusable = false;
                    return Some(value);
                }
            }
        }
        drop(answers);
        let value = prompt();
        let mut answers = self.0.lock().ok()?;
        if let Some(value) = &value {
            if key && !value.is_empty() {
                answers.key = Some((message.to_owned(), value.clone()));
                answers.reusable = false;
            }
        } else {
            answers.cancelled = true;
        }
        value
    }
}

impl Interaction {
    pub(super) fn answer(
        &self,
        message: &str,
        confirm: bool,
        prompt: impl FnOnce() -> Option<String>,
    ) -> Option<String> {
        match self {
            Self::Background => None,
            Self::Interactive => prompt(),
            Self::Bootstrap(auth) => auth.upgrade()?.answer(message, confirm, prompt),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const KEY: &str = "Enter passphrase for key 'test': ";

    #[test]
    fn retries_prompt_again_but_following_processes_reuse_the_last_answer() {
        let auth = Arc::new(BootstrapAuth::default());
        let mode = Interaction::Bootstrap(Arc::downgrade(&auth));
        for value in ["wrong", "right"] {
            assert_eq!(
                mode.answer(KEY, false, || Some(value.into())).as_deref(),
                Some(value)
            );
        }
        for _ in 0..3 {
            auth.next_process();
            assert_eq!(
                mode.answer(KEY, false, || panic!()).as_deref(),
                Some("right")
            );
        }
        drop(auth);
        assert_eq!(mode.answer(KEY, false, || panic!()), None);
    }

    #[test]
    fn unrelated_prompts_are_isolated_and_cancellation_stops_retries() {
        let auth = BootstrapAuth::default();
        auth.answer(KEY, false, || Some("secret".into()));
        auth.next_process();
        for (message, confirm) in [
            (KEY, true),
            ("Password:", false),
            ("Enter passphrase for key 'other':", false),
        ] {
            assert_eq!(
                auth.answer(message, confirm, || Some("new".into()))
                    .as_deref(),
                Some("new")
            );
        }
        assert_eq!(auth.answer(KEY, false, || None), None);
        auth.next_process();
        assert_eq!(auth.answer(KEY, false, || panic!()), None);
        assert_eq!(
            Interaction::Background.answer(KEY, false, || panic!()),
            None
        );
    }
}
