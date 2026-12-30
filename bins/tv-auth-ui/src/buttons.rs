//! Remote button override sub-pages under the Tweaks tab (host-tested).

use crate::catalog::App;
use crate::page::{Block, Control, Row, Tone};
use serde_json::{Map, Value};
use tv_input::{button, BUTTONS};
use tv_proto::markup::escape;

const SYSTEM_APPS: &[(&str, &str)] = &[
    ("org.tizen.menu", "Settings"),
    ("org.tvauth.ui", "TV suite"),
    ("com.samsung.tv.csfs", "Samsung Home"),
];

/// Which Remote buttons screen is open within the Tweaks tab.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Screen {
    #[default]
    None,
    /// List of remote shortcut buttons and their current override.
    List,
    /// Action picker for one button (`id` = `"netflix"`, `"tvplus"`, ...).
    Pick(String),
}

impl Screen {
    pub fn is_open(&self) -> bool {
        !matches!(self, Self::None)
    }

    pub fn trail(&self) -> Vec<String> {
        match self {
            Self::None => Vec::new(),
            Self::List => vec!["Remote buttons".into()],
            Self::Pick(id) => vec!["Remote buttons".into(), button_label(id).into()],
        }
    }

    /// Step back one level; returns the action to focus on the parent page.
    pub fn back(&mut self) -> Option<Action> {
        match std::mem::take(self) {
            Self::None => None,
            Self::List => Some(Action::OpenList),
            Self::Pick(id) => {
                *self = Self::List;
                Some(Action::Pick(id))
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    OpenList,
    Pick(String),
    Choose(String, String),
    ResetAll,
}

pub fn button_label(id: &str) -> &str {
    button(id).map_or(id, |entry| entry.label)
}

/// Active button rules from tv-patchd's `status` JSON (`buttons.rules`).
pub fn rules(patch: Option<&Value>) -> &Map<String, Value> {
    static EMPTY: std::sync::OnceLock<Map<String, Value>> = std::sync::OnceLock::new();
    patch
        .and_then(|patch| patch["buttons"]["rules"].as_object())
        .unwrap_or_else(|| EMPTY.get_or_init(Map::new))
}

/// Human-readable description of a button's configured action.
pub fn action_label(value: Option<&str>, apps: &[App]) -> String {
    match value.unwrap_or_default() {
        "" | "default" => "Default".into(),
        "disabled" => "Disabled".into(),
        "hold" => "Hold to open".into(),
        "dock" => "TV suite dock".into(),
        other => {
            if let Some(app_id) = other.strip_prefix("app:") {
                if let Some((_, name)) = SYSTEM_APPS.iter().find(|(id, _)| *id == app_id) {
                    return (*name).into();
                }
                if let Some(app) = apps.iter().find(|app| app.app_id == app_id) {
                    return app.title.clone();
                }
                app_id.to_owned()
            } else {
                other.to_owned()
            }
        }
    }
}

/// One-line summary shown on the Tweaks tab's `Remote buttons` row.
pub fn summary(patch: Option<&Value>, apps: &[App]) -> String {
    let map = rules(patch);
    if map.is_empty() {
        return "Override Netflix, Samsung TV Plus, Prime Video, YouTube and Disney+ \u{00b7} all default"
            .into();
    }
    let mut parts = Vec::new();
    for entry in BUTTONS {
        if let Some(value) = map.get(entry.id).and_then(Value::as_str) {
            parts.push(format!(
                "{}: {}",
                entry.label,
                action_label(Some(value), apps)
            ));
        }
    }
    // Include any custom `key:<num>` entries saved via CLI.
    for (key, value) in map {
        if button(key).is_none() {
            if let Some(value) = value.as_str() {
                parts.push(format!("{key}: {}", action_label(Some(value), apps)));
            }
        }
    }
    if parts.len() <= 3 {
        parts.join(" \u{00b7} ")
    } else {
        format!(
            "{} \u{00b7} {} \u{00b7} +{} more",
            parts[0],
            parts[1],
            parts.len() - 2
        )
    }
}

/// Build the `Remote buttons` list screen.
pub fn list_page<A>(
    patch: Option<&Value>,
    apps: &[App],
    wrap: impl Fn(Action) -> A,
) -> Vec<Block<A>> {
    let mut blocks = Vec::new();
    let map = rules(patch);
    let errors: Vec<&str> = patch
        .and_then(|patch| patch["buttons"]["errors"].as_array())
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if !errors.is_empty() {
        blocks.push(Block::Paragraph {
            markup: format!("<warn>{}</warn>", escape(&errors.join(" \u{00b7} "))),
            size: 22,
        });
    }
    let grabbed: Vec<&str> = patch
        .and_then(|patch| patch["buttons"]["grabbed"].as_array())
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let intro = if !grabbed.is_empty() {
        format!(
            "Intercepts shortcut buttons on the physical remote without modifying apps. \
             Active on: {}.",
            escape(&grabbed.join(", "))
        )
    } else if map.is_empty() {
        "Intercepts shortcut buttons on the physical remote without modifying apps. \
         Nothing is overridden yet, so the remote is untouched."
            .into()
    } else {
        "Intercepts shortcut buttons on the physical remote without modifying apps. \
         Waiting for a physical remote device."
            .into()
    };
    blocks.push(Block::Paragraph {
        markup: format!("<muted>{intro}</muted>"),
        size: 22,
    });

    blocks.push(Block::Section("Shortcut buttons".into()));
    let rows = BUTTONS
        .iter()
        .map(|entry| {
            let current = map.get(entry.id).and_then(Value::as_str);
            Row::link(
                entry.label,
                action_label(current, apps),
                wrap(Action::Pick(entry.id.into())),
            )
        })
        .collect();
    blocks.push(Block::Rows(rows));

    if !map.is_empty() {
        let mut reset = Row::text(
            "Reset all buttons",
            "Restore every shortcut button to normal TV behavior",
        );
        reset.controls.push(Control::Button {
            label: "Reset".into(),
            tone: Tone::Danger,
            action: wrap(Action::ResetAll),
        });
        blocks.push(Block::Section("Reset".into()));
        blocks.push(Block::Rows(vec![reset]));
    }
    blocks
}

/// Build the action picker screen for one button.
pub fn pick_page<A>(
    button_id: &str,
    patch: Option<&Value>,
    apps: &[App],
    wrap: impl Fn(Action) -> A,
) -> Vec<Block<A>> {
    let current = rules(patch)
        .get(button_id)
        .and_then(Value::as_str)
        .unwrap_or("default");
    let choice = |title: &str, value: &str, detail: &str| {
        let selected = current == value;
        let subtitle = if selected {
            format!("Current \u{00b7} {detail}")
        } else {
            detail.to_owned()
        };
        Row::item(
            if selected {
                format!("\u{2713} {title}")
            } else {
                title.to_owned()
            },
            subtitle,
            wrap(Action::Choose(button_id.to_owned(), value.to_owned())),
        )
    };

    let mut blocks = vec![
        Block::Section("Behavior".into()),
        Block::Rows(vec![
            choice("Default", "default", "Normal TV behavior"),
            choice("Disabled", "disabled", "Ignore accidental presses"),
            choice(
                "Hold to open",
                "hold",
                "Ignore brief presses; hold 0.6 s to open normally",
            ),
            choice("TV suite dock", "dock", "Open or close the dock"),
        ]),
    ];

    let mut app_rows: Vec<Row<A>> = SYSTEM_APPS
        .iter()
        .map(|(app_id, name)| {
            let value = format!("app:{app_id}");
            choice(name, &value, app_id)
        })
        .collect();
    for app in apps {
        if SYSTEM_APPS.iter().any(|(id, _)| *id == app.app_id) {
            continue;
        }
        let value = format!("app:{}", app.app_id);
        app_rows.push(choice(&app.title, &value, &app.app_id));
    }
    blocks.push(Block::Section("Open an app instead".into()));
    blocks.push(Block::Rows(app_rows));
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_apps() -> Vec<App> {
        vec![
            App {
                id: "1".into(),
                title: "Kodi".into(),
                app_id: "org.xbmc.kodi".into(),
                icon: None,
                launches: 5,
            },
            App {
                id: "2".into(),
                title: "YouTube".into(),
                app_id: "com.samsung.tv.cobalt-yt".into(),
                icon: None,
                launches: 3,
            },
        ]
    }

    #[test]
    fn summarizes_and_navigates_screens() {
        let apps = sample_apps();
        let patch = json!({
            "buttons": {
                "rules": {
                    "netflix": "disabled",
                    "prime": "hold",
                    "tvplus": "app:org.xbmc.kodi"
                },
                "grabbed": ["Smart Control 2016"],
                "errors": []
            }
        });
        assert_eq!(
            summary(Some(&patch), &apps),
            "Netflix: Disabled \u{00b7} Samsung TV Plus: Kodi \u{00b7} Prime Video: Hold to open"
        );
        assert!(summary(None, &apps).contains("all default"));

        let mut screen = Screen::Pick("netflix".into());
        assert_eq!(screen.trail(), ["Remote buttons", "Netflix"]);
        assert_eq!(screen.back(), Some(Action::Pick("netflix".into())));
        assert_eq!(screen, Screen::List);
        assert_eq!(screen.back(), Some(Action::OpenList));
        assert_eq!(screen, Screen::None);
        assert_eq!(screen.back(), None);
    }

    #[test]
    fn picker_marks_current_choice_and_lists_apps() {
        let apps = sample_apps();
        let patch = json!({"buttons": {"rules": {"netflix": "app:org.xbmc.kodi"}}});
        let blocks = pick_page("netflix", Some(&patch), &apps, |a| a);
        let Block::Rows(app_rows) = &blocks[3] else {
            panic!("expected app rows");
        };
        let kodi = app_rows
            .iter()
            .find(|row| row.subtitle.contains("org.xbmc.kodi"))
            .unwrap();
        assert!(kodi.title.starts_with('\u{2713}'));
        assert!(kodi.subtitle.starts_with("Current"));
    }
}
