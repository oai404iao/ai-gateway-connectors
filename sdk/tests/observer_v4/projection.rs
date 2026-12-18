//! Retain only the fixture's scalar fields, even when a single `data:` line is huge.

use json_skimmer::{ContainerKind, Event, Mode, Parser, StringKind};
use serde_json::{Map, Value};

pub struct Projection {
    parser: Parser,
    fields: Fields,
}

impl Default for Projection {
    fn default() -> Self {
        Self {
            parser: Parser::with_max_depth(Mode::Single, 64.try_into().unwrap()),
            fields: Fields::default(),
        }
    }
}

impl Projection {
    pub fn is_empty(&self) -> bool {
        self.parser.offset() == 0
    }
    pub fn push(&mut self, bytes: &[u8]) {
        self.parser.push(bytes, |event| self.fields.observe(event));
    }
    pub fn finish(mut self) -> Value {
        self.parser.finish(|event| self.fields.observe(event));
        if self.fields.invalid {
            return Value::Null;
        }
        Value::Object(self.fields.root)
    }
}

#[derive(Default)]
struct Fields {
    root: Map<String, Value>,
    depth: usize,
    in_bill: bool,
    key: Option<String>,
    token: Option<Vec<u8>>,
    invalid: bool,
}

impl Fields {
    fn observe(&mut self, event: Event<'_>) {
        if self.invalid {
            return;
        }
        match event {
            Event::Invalid(_)
            | Event::CandidateStart {
                kind: ContainerKind::Array,
                ..
            } => self.invalid = true,
            Event::ObjectStart { .. } | Event::ArrayStart { .. } => {
                if self.depth == 1
                    && self.key.as_deref() == Some("bill")
                    && matches!(event, Event::ObjectStart { .. })
                {
                    self.insert(Value::Object(Map::new()));
                    self.in_bill = true;
                } else {
                    self.insert(Value::Null);
                }
                self.depth += 1;
            }
            Event::ObjectEnd { .. } | Event::ArrayEnd { .. } => {
                self.depth -= 1;
                if self.depth == 1 {
                    self.in_bill = false;
                }
            }
            Event::StringStart { kind, .. } => {
                let keep = if kind == StringKind::Key {
                    self.depth == 1 || (self.depth == 2 && self.in_bill)
                } else {
                    self.key.is_some()
                };
                self.token = keep.then(|| vec![b'"']);
            }
            Event::NumberStart { .. } => self.token = self.key.as_ref().map(|_| Vec::new()),
            Event::StringFragment { bytes, .. } | Event::NumberFragment { bytes, .. } => {
                if let Some(buf) = &mut self.token {
                    if buf.len().saturating_add(bytes.len()) <= 1024 {
                        buf.extend_from_slice(bytes);
                    } else {
                        self.token = None;
                    }
                }
            }
            Event::StringEnd { kind, .. } => {
                let value = self.token.take().and_then(|mut raw| {
                    raw.push(b'"');
                    serde_json::from_slice::<String>(&raw).ok()
                });
                if kind == StringKind::Key {
                    self.key = value.filter(|k| match self.depth {
                        1 => matches!(
                            k.as_str(),
                            "op" | "rid" | "engine" | "lane" | "bill" | "n" | "reason" | "detail"
                        ),
                        2 if self.in_bill => matches!(k.as_str(), "in" | "out"),
                        _ => false,
                    });
                } else {
                    self.insert(Value::from(value));
                }
            }
            Event::NumberEnd { .. } => {
                let number = self
                    .token
                    .take()
                    .and_then(|raw| serde_json::from_slice::<i64>(&raw).ok());
                self.insert(Value::from(number));
            }
            Event::Boolean { .. } | Event::Null { .. } => self.insert(Value::Null),
            _ => {}
        }
    }

    fn insert(&mut self, value: Value) {
        let Some(key) = self.key.take() else { return };
        let parent = if self.in_bill {
            self.root
                .get_mut("bill")
                .and_then(Value::as_object_mut)
                .expect("bill opened as an object")
        } else {
            &mut self.root
        };
        self.invalid = parent.insert(key, value).is_some();
    }
}
