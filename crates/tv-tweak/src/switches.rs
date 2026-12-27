use crate::{log, unix_now, Tweak};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// Every tweak with its switch: what tv-patchd's control socket works on.
pub struct Switches {
    tweaks: Vec<Box<dyn Tweak>>,
    on: BTreeMap<String, bool>,
    at: u64,
    errors: Vec<String>,
}

impl Switches {
    /// `saved` is [`Self::config`] as it was stored.
    pub fn new(tweaks: Vec<Box<dyn Tweak>>, saved: &BTreeMap<String, bool>) -> Self {
        let mut switches = Self {
            tweaks,
            on: BTreeMap::new(),
            at: 0,
            errors: Vec::new(),
        };
        switches.on = switches.known(saved);
        switches
    }

    /// Every tweak's id and whether it is on; a missing one is off.
    fn known(&self, config: &BTreeMap<String, bool>) -> BTreeMap<String, bool> {
        self.tweaks
            .iter()
            .map(|tweak| (tweak.id(), config.get(tweak.id()) == Some(&true)))
            .map(|(id, on)| (id.to_owned(), on))
            .collect()
    }

    pub fn config(&self) -> &BTreeMap<String, bool> {
        &self.on
    }

    pub fn reconcile(&mut self) {
        self.errors.clear();
        for tweak in &mut self.tweaks {
            self.errors.extend(tweak.reconcile(self.on[tweak.id()]));
        }
        self.at = unix_now();
        for error in &self.errors {
            log(error);
        }
    }

    /// Replace all switches; `save` stores them before anything is changed.
    /// Returns what to tell the user.
    pub fn set(
        &mut self,
        config: &BTreeMap<String, bool>,
        save: impl FnOnce(&BTreeMap<String, bool>),
    ) -> String {
        let config = self.known(config);
        let before = std::mem::replace(&mut self.on, config);
        save(&self.on);
        self.reconcile();
        let mut messages = Vec::new();
        for tweak in &mut self.tweaks {
            let on = self.on[tweak.id()];
            if on != before[tweak.id()] {
                messages.push(tweak.switched(on));
            }
        }
        messages.join(" ")
    }

    /// Update one tweak, or every one that can; returns what to tell the user.
    pub fn update(&mut self, id: Option<&str>) -> Result<String, String> {
        let mut messages = Vec::new();
        for tweak in &mut self.tweaks {
            if id.is_some_and(|id| id != tweak.id()) {
                continue;
            }
            match tweak.update() {
                Some(Ok(message)) => messages.push(message),
                Some(Err(error)) => {
                    log(&format!("update {}: {error}", tweak.id()));
                    let title = tweak.status(self.on[tweak.id()]).title;
                    messages.push(format!("{title} update failed: {error}"));
                }
                None => {}
            }
        }
        if messages.is_empty() {
            return Err("nothing to update".into());
        }
        self.reconcile();
        Ok(messages.join(" "))
    }

    pub fn status(&self, message: Option<&str>) -> Value {
        let tweaks: Vec<Value> = self
            .tweaks
            .iter()
            .map(|tweak| {
                let on = self.on[tweak.id()];
                let mut status = json!(tweak.status(on));
                status["id"] = json!(tweak.id());
                status["on"] = json!(on);
                status
            })
            .collect();
        json!({
            "status": "ok",
            "config": self.on,
            "tweaks": tweaks,
            "report": {"at": self.at, "errors": self.errors},
            "message": message,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Status;
    use std::cell::RefCell;
    use std::rc::Rc;

    type Calls = Rc<RefCell<Vec<String>>>;

    struct Fake(&'static str, Calls);

    impl Tweak for Fake {
        fn id(&self) -> &'static str {
            self.0
        }
        fn reconcile(&mut self, on: bool) -> Vec<String> {
            self.1.borrow_mut().push(format!("{} {on}", self.0));
            vec![format!("{} failed", self.0)]
        }
        fn switched(&mut self, on: bool) -> &'static str {
            self.1
                .borrow_mut()
                .push(format!("{} switched {on}", self.0));
            "Flipped."
        }
        fn status(&self, _: bool) -> Status {
            Status {
                title: "Fake",
                tile: Some(("1".into(), "fakes")),
                ..Status::default()
            }
        }
        fn update(&mut self) -> Option<Result<String, String>> {
            (self.0 == "a").then(|| Err("offline".into()))
        }
    }

    fn switches(saved: Value) -> (Switches, Calls) {
        let calls = Calls::default();
        let tweaks: Vec<Box<dyn Tweak>> = vec![
            Box::new(Fake("a", calls.clone())),
            Box::new(Fake("b", calls.clone())),
        ];
        let saved = serde_json::from_value(saved).unwrap();
        (Switches::new(tweaks, &saved), calls)
    }

    #[test]
    fn only_a_changed_switch_is_announced_and_unknown_ones_are_dropped() {
        let (mut switches, calls) = switches(json!({"a": true, "gone": true}));
        assert_eq!(json!(switches.config()), json!({"a": true, "b": false}));

        let config = serde_json::from_value(json!({"a": true, "b": true, "x": true})).unwrap();
        let mut saved = Value::Null;
        let message = switches.set(&config, |on| saved = json!(on));
        assert_eq!(message, "Flipped.");
        assert_eq!(saved, json!({"a": true, "b": true}));
        assert_eq!(*calls.borrow(), ["a true", "b true", "b switched true"]);

        // Undo: everything missing is off.
        calls.borrow_mut().clear();
        switches.set(&BTreeMap::new(), |_| {});
        assert_eq!(
            *calls.borrow(),
            ["a false", "b false", "a switched false", "b switched false"]
        );
    }

    #[test]
    fn reports_and_updates() {
        let (mut switches, _) = switches(json!({"b": true}));
        assert_eq!(
            switches.update(None),
            Ok("Fake update failed: offline".into())
        );
        assert_eq!(switches.update(Some("b")), Err("nothing to update".into()));
        let status = switches.status(None);
        assert_eq!(status["report"]["errors"], json!(["a failed", "b failed"]));
        assert_eq!(status["tweaks"][1]["id"], "b");
        assert_eq!(status["tweaks"][1]["on"], true);
        assert_eq!(status["tweaks"][1]["tile"], json!(["1", "fakes"]));
    }
}
