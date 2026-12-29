//! The events of a debugging session (ADR-0035, section 3), one type for every place that makes, prints or reads one.
//!
//! The JSON form is these declarations: the variant is the `event` field, the fields are the documented fields. An
//! `Event` displays as its JSON line.

use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "event", rename_all = "lowercase")]
pub enum Event {
    Stopped(Stopped),
    /// What the frame left by `finish` returned (`None`: it did not complete a statement).
    Returned {
        function: String,
        value: Option<String>,
    },
    /// `watch NAME` was set; the value is `None` when the local is not bound yet.
    Watching {
        name: String,
        function: String,
        value: Option<String>,
    },
    Value {
        name: String,
        value: String,
    },
    Locals {
        function: String,
        bindings: Vec<Binding>,
    },
    /// Innermost frame first.
    Stack {
        frames: Vec<Frame>,
    },
    Output {
        stream: Stream,
        text: String,
    },
    Exited {
        code: i32,
        steps: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    /// A command the debugger could not carry out.
    Error {
        command: String,
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Stopped {
    pub reason: Reason,
    pub step: u64,
    pub task: usize,
    pub function: String,
    #[serde(flatten)]
    pub at: Option<Place>,
    /// Journal events answered so far (replay only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect: Option<u64>,
    #[serde(flatten)]
    pub detail: Detail,
}

/// What a stop says besides where it is.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Detail {
    /// The failure, or why a breakpoint's condition could not be evaluated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The condition of the breakpoint that stopped the run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
    #[serde(flatten)]
    pub change: Option<Change>,
}

/// A watched local changed (`None`: not bound).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Change {
    pub watch: String,
    pub old: Option<String>,
    pub new: Option<String>,
}

/// Why the run stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Reason {
    Start,
    Breakpoint,
    Step,
    Next,
    Finish,
    Back,
    Effect,
    Watch,
    Failure,
}

/// A source position; the file is relative to the program's directory when it lies inside it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Place {
    pub file: String,
    pub line: usize,
    pub column: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Binding {
    pub name: String,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Frame {
    pub function: String,
    #[serde(flatten)]
    pub at: Option<Place>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Stream {
    Stdout,
    Stderr,
}

/// The word an event shows for a declared name (`Reason::Breakpoint` is `breakpoint`), as in the JSON form.
impl std::fmt::Display for Reason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.serialize(f)
    }
}

impl std::fmt::Display for Event {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // through `Value`, whose key order is the one `--json` has always had
        serde_json::to_value(self)
            .map_err(|_| std::fmt::Error)?
            .fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_json_form_has_the_documented_fields() {
        let place = Place {
            file: "main.wj".into(),
            line: 4,
            column: 5,
        };
        let stop = |at, effect, detail| {
            Event::Stopped(Stopped {
                reason: Reason::Watch,
                step: 7,
                task: 0,
                function: "main".into(),
                at,
                effect,
                detail,
            })
        };
        let change = Some(Change {
            watch: "n".into(),
            old: None,
            new: Some("1".into()),
        });
        let cases = [
            (
                stop(
                    Some(place.clone()),
                    Some(2),
                    Detail {
                        change,
                        ..Detail::default()
                    },
                ),
                json!({"event": "stopped", "reason": "watch", "step": 7, "task": 0, "function": "main", "file": "main.wj", "line": 4, "column": 5, "effect": 2, "watch": "n", "old": null, "new": "1"}),
            ),
            (
                stop(None, None, Detail::default()),
                json!({"event": "stopped", "reason": "watch", "step": 7, "task": 0, "function": "main"}),
            ),
            (
                Event::Returned {
                    function: "f".into(),
                    value: None,
                },
                json!({"event": "returned", "function": "f", "value": null}),
            ),
            (
                Event::Watching {
                    name: "n".into(),
                    function: "f".into(),
                    value: None,
                },
                json!({"event": "watching", "name": "n", "function": "f", "value": null}),
            ),
            (
                Event::Stack {
                    frames: vec![Frame {
                        function: "f".into(),
                        at: None,
                    }],
                },
                json!({"event": "stack", "frames": [{"function": "f"}]}),
            ),
            (
                Event::Output {
                    stream: Stream::Stderr,
                    text: "x\n".into(),
                },
                json!({"event": "output", "stream": "stderr", "text": "x\n"}),
            ),
            (
                Event::Exited {
                    code: 0,
                    steps: 3,
                    message: None,
                },
                json!({"event": "exited", "code": 0, "steps": 3}),
            ),
        ];
        for (event, want) in cases {
            assert_eq!(event.to_string(), want.to_string());
        }
    }
}
