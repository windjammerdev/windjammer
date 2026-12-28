//! Text rendering of debugger events, for people (`--json` prints the events themselves).

use super::event::{Event, Place, Stopped};

fn at(place: &Option<Place>) -> String {
    place.as_ref().map_or_else(String::new, |p| {
        format!(" at {}:{}:{}", p.file, p.line, p.column)
    })
}

fn bound(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("<unset>")
}

fn stopped(s: &Stopped) -> String {
    let mut t = format!(
        "[step {}] {} in {}{}",
        s.step,
        s.reason,
        s.function,
        at(&s.at)
    );
    if let Some(c) = &s.detail.change {
        t.push_str(&format!(
            ": {}: {} -> {}",
            c.watch,
            bound(&c.old),
            bound(&c.new)
        ));
    }
    if let Some(c) = &s.detail.condition {
        t.push_str(&format!(": if {c}"));
    }
    if let Some(m) = &s.detail.message {
        t.push_str(&format!(": {m}"));
    }
    t
}

pub fn text(e: &Event) -> String {
    match e {
        Event::Stopped(s) => stopped(s),
        Event::Returned { function, value } => {
            format!("{function} returned {}", value.as_deref().unwrap_or("()"))
        }
        Event::Watching {
            name,
            function,
            value,
        } => format!("watching {name} in {function} (now {})", bound(value)),
        Event::Value { name, value } => format!("{name} = {value}"),
        Event::Locals { function, bindings } => {
            let parts: Vec<String> = bindings
                .iter()
                .map(|b| format!("{} = {}", b.name, b.value))
                .collect();
            format!(
                "locals of {function}: {}",
                if parts.is_empty() {
                    "(none)".into()
                } else {
                    parts.join(", ")
                }
            )
        }
        Event::Stack { frames } => frames
            .iter()
            .enumerate()
            .map(|(i, f)| format!("#{i} {}{}", f.function, at(&f.at)))
            .collect::<Vec<_>>()
            .join("\n"),
        Event::Output { text, .. } => text.trim_end_matches('\n').to_string(),
        Event::Exited {
            code,
            steps,
            message,
        } => {
            let mut t = format!("[exited] status {code} after {steps} steps");
            if let Some(m) = message {
                t.push_str(&format!("\n{}", m.trim_end()));
            }
            t
        }
        Event::Error { command, message } => format!("error: {command}: {message}"),
    }
}

#[cfg(test)]
mod tests {
    use super::super::event::{Detail, Event, Place, Reason, Stopped};
    use super::text;

    #[test]
    fn events_render_as_one_readable_line() {
        let e = Event::Stopped(Stopped {
            reason: Reason::Failure,
            step: 7,
            task: 0,
            function: "main".into(),
            at: Some(Place {
                file: "main.wj".into(),
                line: 4,
                column: 5,
            }),
            effect: None,
            detail: Detail {
                message: Some("boom".into()),
                ..Detail::default()
            },
        });
        assert_eq!(text(&e), "[step 7] failure in main at main.wj:4:5: boom");
        assert_eq!(
            text(&Event::Value {
                name: "x".into(),
                value: "3".into()
            }),
            "x = 3"
        );
        assert_eq!(
            text(&Event::Exited {
                code: 101,
                steps: 9,
                message: None
            }),
            "[exited] status 101 after 9 steps"
        );
    }
}
