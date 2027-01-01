//! Edits to the runtime's configuration on their way to the runtime.

use openvrx_brand::theme::Tone;
use openvrx_config::RuntimeConfig;

use crate::model::{Model, Notice};

/// A change is sent this long after the last one, so sliders don't flood the
/// runtime.
const SETTLE: f64 = 0.35;
/// The picture's colours are chosen by eye, so they are sent while a slider
/// still moves, but not more often than this.
const LIVE: f64 = 0.1;
/// The runtime has this long to report the new configuration.
const CONFIRM: f64 = 3.0;

/// Edits to the runtime configuration.
#[derive(Default)]
pub struct ConfigEditor {
    draft: Option<RuntimeConfig>,
    changed_at: Option<f64>,
    sent_at: Option<f64>,
    /// What was sent last.
    sent: Option<RuntimeConfig>,
}

/// What is to be done about an edit.
#[derive(Debug)]
pub enum Step {
    /// Send this configuration (TOML) to the runtime.
    Send(String),
    /// Tell the user that the edit came to nothing.
    Tell(Notice),
}

impl ConfigEditor {
    /// The configuration to show: the pending draft, else the runtime's.
    pub fn current(&self, model: &Model) -> Option<RuntimeConfig> {
        self.draft.clone().or_else(|| model.config.clone())
    }

    /// Record a change made by the user.  One the runtime wouldn't accept is
    /// refused, with the reason for the user.
    pub fn set(&mut self, config: RuntimeConfig, now: f64) -> Result<(), Notice> {
        if let Err(e) = config.validate() {
            tracing::warn!(error = %e, "refused an invalid configuration edit");
            return Err(Notice::new(Tone::Warn, "This change can't be used", format!("{e}. The setting keeps its old value.")));
        }
        self.draft = Some(config);
        self.changed_at = Some(now);
        Ok(())
    }

    /// True while changes have not been confirmed by the runtime.
    pub fn pending(&self) -> bool {
        self.draft.is_some()
    }

    /// Take the change that the runtime hasn't confirmed yet, if there is one:
    /// OpenVRX closes.  `runtime` is as in [`step`](Self::step).
    pub fn take_unsaved(&mut self, runtime: Option<&RuntimeConfig>) -> Option<RuntimeConfig> {
        std::mem::take(self).draft.filter(|draft| runtime != Some(draft))
    }

    /// Whether a change can go out before the user pauses: only the colours are
    /// others than the runtime has, and it is through with the last ones.
    fn is_live(&self, draft: &RuntimeConfig, runtime: Option<&RuntimeConfig>, now: f64) -> bool {
        let Some(runtime) = runtime.filter(|runtime| self.sent.as_ref().is_none_or(|sent| sent == *runtime)) else { return false };
        let mut same = draft.clone();
        same.compositor.color = runtime.compositor.color;
        same == *runtime && self.sent_at.is_none_or(|sent| now - sent >= LIVE)
    }

    /// The runtime refused the last change (and the user was told).
    pub fn refused(&mut self) {
        // What was changed since then is still to be sent.
        if self.changed_at.is_none() {
            *self = ConfigEditor::default();
        }
    }

    /// Call every frame.  `runtime` is the configuration the runtime reported
    /// last.
    pub fn step(&mut self, runtime: Option<&RuntimeConfig>, connected: bool, now: f64) -> Option<Step> {
        let draft = self.draft.as_ref()?;
        if !connected {
            let saved = self.changed_at.is_none() && runtime == Some(draft);
            *self = ConfigEditor::default();
            let lost = Notice::new(Tone::Warn, "Your last change wasn't saved", "The runtime stopped before it could take it.");
            return (!saved).then_some(Step::Tell(lost));
        }
        if let Some(changed) = self.changed_at {
            if now - changed <= SETTLE && !self.is_live(draft, runtime, now) {
                return None;
            }
            self.changed_at = None;
            self.sent_at = Some(now);
            self.sent = Some(draft.clone());
            return Some(match toml::to_string_pretty(draft) {
                Ok(text) => Step::Send(text),
                Err(e) => {
                    tracing::error!(error = %e, "could not serialize the configuration");
                    *self = ConfigEditor::default();
                    Step::Tell(Notice::new(Tone::Bad, "Couldn't save the change", e.to_string()))
                }
            });
        }
        if runtime == Some(draft) {
            *self = ConfigEditor::default();
        } else if self.sent_at.is_none_or(|sent| now - sent > CONFIRM) {
            let keys = diff(Some(draft), runtime.unwrap_or(draft));
            tracing::warn!(settings = ?keys, "the runtime uses other values than it was sent");
            *self = ConfigEditor::default();
            let body = match keys.first() {
                Some(key) => format!("The runtime still uses its own value for {key}. Its log says why."),
                None => "The runtime didn't confirm it.".to_owned(),
            };
            return Some(Step::Tell(Notice::new(Tone::Warn, "Your change wasn't taken", body)));
        }
        None
    }
}

/// Dotted keys whose values differ between two configurations.
pub fn diff(before: Option<&RuntimeConfig>, after: &RuntimeConfig) -> Vec<String> {
    fn walk(prefix: &str, a: Option<&toml::Value>, b: &toml::Value, out: &mut Vec<String>) {
        match (a, b) {
            (Some(toml::Value::Table(ta)), toml::Value::Table(tb)) => {
                for (k, vb) in tb {
                    let key = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                    walk(&key, ta.get(k), vb, out);
                }
            }
            (Some(va), vb) if va == vb => {}
            _ => out.push(prefix.to_owned()),
        }
    }
    let Some(before) = before else { return vec!["(first edit)".into()] };
    let (Ok(a), Ok(b)) = (toml::Value::try_from(before), toml::Value::try_from(after)) else { return vec!["(unserializable)".into()] };
    let mut out = Vec::new();
    walk("", Some(&a), &b, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edited() -> RuntimeConfig {
        let mut config = RuntimeConfig::default();
        config.compositor.render_scale = 1.5;
        config
    }

    fn tell(step: Option<Step>) -> Notice {
        match step {
            Some(Step::Tell(notice)) => notice,
            other => panic!("expected a message, got {other:?}"),
        }
    }

    #[test]
    fn an_invalid_edit_is_refused_with_its_reason() {
        let mut editor = ConfigEditor::default();
        let mut config = RuntimeConfig::default();
        config.compositor.render_scale = 99.0;
        let notice = editor.set(config, 0.0).unwrap_err();
        assert!(notice.body.contains("render scale"), "{}", notice.body);
        assert!(!editor.pending());
        // The valid edit before it isn't lost.
        editor.set(edited(), 0.0).unwrap();
        let mut broken = edited();
        broken.compositor.fixed_foveated = -1.0;
        assert!(editor.set(broken, 0.1).is_err());
        assert_eq!(editor.draft, Some(edited()));
    }

    #[test]
    fn edits_are_sent_once_the_user_pauses() {
        let (mut editor, old) = (ConfigEditor::default(), RuntimeConfig::default());
        editor.set(edited(), 10.0).unwrap();
        assert!(editor.step(Some(&old), true, 10.2).is_none());
        editor.set(edited(), 10.3).unwrap();
        assert!(editor.step(Some(&old), true, 10.6).is_none());
        let Some(Step::Send(text)) = editor.step(Some(&old), true, 10.7) else { panic!("it is time") };
        assert_eq!(toml::from_str::<RuntimeConfig>(&text).unwrap(), edited());
        assert!(editor.step(Some(&old), true, 11.0).is_none() && editor.pending());
        assert!(editor.step(Some(&edited()), true, 11.1).is_none() && !editor.pending());
    }

    #[test]
    fn colors_are_sent_while_a_slider_moves() {
        let color = |contrast: f32| {
            let mut config = RuntimeConfig::default();
            config.compositor.color.contrast = contrast;
            config
        };
        let sent = |step: Option<Step>| match step {
            Some(Step::Send(text)) => toml::from_str::<RuntimeConfig>(&text).unwrap().compositor.color.contrast,
            other => panic!("nothing was sent: {other:?}"),
        };
        let (mut editor, old) = (ConfigEditor::default(), RuntimeConfig::default());
        editor.set(color(1.1), 10.0).unwrap();
        assert_eq!(sent(editor.step(Some(&old), true, 10.0)), 1.1);
        // The runtime isn't through with it.
        editor.set(color(1.2), 10.15).unwrap();
        assert!(editor.step(Some(&old), true, 10.15).is_none());
        // It is, and the slider has moved on.
        assert_eq!(sent(editor.step(Some(&color(1.1)), true, 10.2)), 1.2);
        editor.set(color(1.3), 10.25).unwrap();
        assert!(editor.step(Some(&color(1.2)), true, 10.25).is_none(), "too soon");
        assert_eq!(editor.draft, Some(color(1.3)), "the slider doesn't jump back");
        assert_eq!(sent(editor.step(Some(&color(1.2)), true, 10.31)), 1.3);
        assert!(editor.step(Some(&color(1.3)), true, 10.4).is_none() && !editor.pending());
        // With anything else in it, it waits for the pause.
        let mut both = color(0.9);
        both.compositor.render_scale = 1.5;
        editor.set(both, 11.0).unwrap();
        assert!(editor.step(Some(&color(1.3)), true, 11.2).is_none());
        assert_eq!(sent(editor.step(Some(&color(1.3)), true, 11.4)), 0.9);
    }

    #[test]
    fn an_edit_that_comes_to_nothing_is_reported() {
        let old = RuntimeConfig::default();
        // The runtime keeps its value.
        let mut editor = ConfigEditor::default();
        editor.set(edited(), 0.0).unwrap();
        assert!(matches!(editor.step(Some(&old), true, 1.0), Some(Step::Send(_))));
        assert!(tell(editor.step(Some(&old), true, 5.0)).body.contains("compositor.render_scale"));
        assert!(!editor.pending());
        // The runtime ends first.
        editor.set(edited(), 6.0).unwrap();
        assert!(tell(editor.step(Some(&old), false, 6.1)).title.contains("wasn't saved"));
        assert!(editor.step(None, false, 6.2).is_none());
    }

    #[test]
    fn a_change_is_unsaved_until_the_runtime_has_it() {
        let old = RuntimeConfig::default();
        let mut editor = ConfigEditor::default();
        assert_eq!(editor.take_unsaved(Some(&old)), None);
        editor.set(edited(), 0.0).unwrap();
        assert_eq!(editor.take_unsaved(Some(&old)), Some(edited()), "not sent yet");
        assert!(!editor.pending());
        editor.set(edited(), 1.0).unwrap();
        assert!(matches!(editor.step(Some(&old), true, 2.0), Some(Step::Send(_))));
        assert_eq!(editor.take_unsaved(Some(&old)), Some(edited()), "sent, but it may not have arrived");
        editor.set(edited(), 3.0).unwrap();
        assert_eq!(editor.take_unsaved(Some(&edited())), None);
    }

    #[test]
    fn a_refusal_ends_the_edit_but_not_a_newer_one() {
        let old = RuntimeConfig::default();
        let mut editor = ConfigEditor::default();
        editor.set(edited(), 0.0).unwrap();
        assert!(editor.step(Some(&old), true, 1.0).is_some());
        editor.refused();
        assert!(!editor.pending() && editor.step(Some(&old), true, 9.0).is_none(), "the user was told already");
        editor.set(edited(), 10.0).unwrap();
        editor.refused();
        assert!(editor.pending());
    }
}
