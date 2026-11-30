//! Data shapes stored in the queue and accepted from agents.

use serde::{Deserialize, Serialize};

/// Lifecycle of a question. Serialised lowercase; also the `--status` filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Posed,
    Answered,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Posed => "posed",
            Status::Answered => "answered",
        }
    }
}

/// One user-facing option. `pros` and `cons` are plain lists, so serde rejects `null`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChoiceOption {
    pub label: String,
    pub pros: Vec<String>,
    pub cons: Vec<String>,
}

/// The human's answer: one of the posted options, or free text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Answer {
    #[serde(rename = "option")]
    Choice {
        index: usize,
        label: String,
    },
    FreeText {
        text: String,
    },
}

/// What `queuey ask` accepts. Id, status, timestamps and answer are set by the tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewQuestion {
    pub context: String,
    pub question: String,
    pub options: Vec<ChoiceOption>,
}

impl NewQuestion {
    /// Checks the rules serde cannot express. The error names the offending field.
    pub fn validate(&self) -> Result<(), String> {
        if self.context.trim().is_empty() {
            return Err("context must not be blank".to_string());
        }
        if self.question.trim().is_empty() {
            return Err("question must not be blank".to_string());
        }
        for (i, option) in self.options.iter().enumerate() {
            if option.label.trim().is_empty() {
                return Err(format!("options[{i}].label must not be blank"));
            }
            check_list(&option.pros, &format!("options[{i}].pros"))?;
            check_list(&option.cons, &format!("options[{i}].cons"))?;
        }
        Ok(())
    }
}

fn check_list(items: &[String], field: &str) -> Result<(), String> {
    if items.is_empty() {
        return Err(format!("{field} must have at least one item"));
    }
    for (j, item) in items.iter().enumerate() {
        if item.trim().is_empty() {
            return Err(format!("{field}[{j}] must not be blank"));
        }
    }
    Ok(())
}

/// A stored question, one per file at `./.queuey/questions/<id>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    pub id: String,
    pub status: Status,
    pub created_at: String,
    pub answered_at: Option<String>,
    pub context: String,
    pub question: String,
    pub options: Vec<ChoiceOption>,
    pub answer: Option<Answer>,
}

impl Question {
    pub fn new(id: String, new: NewQuestion, created_at: String) -> Self {
        Question {
            id,
            status: Status::Posed,
            created_at,
            answered_at: None,
            context: new.context,
            question: new.question,
            options: new.options,
            answer: None,
        }
    }

    pub fn is_answered(&self) -> bool {
        self.status == Status::Answered
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> Result<NewQuestion, serde_json::Error> {
        serde_json::from_str(json)
    }

    #[test]
    fn null_pros_is_rejected_by_serde() {
        let err = parse(
            r#"{"context":"c","question":"q","options":[{"label":"a","pros":null,"cons":["x"]}]}"#,
        )
        .unwrap_err();
        assert!(err.to_string().contains("null"), "{err}");
    }

    #[test]
    fn missing_cons_is_rejected_by_serde() {
        let err = parse(r#"{"context":"c","question":"q","options":[{"label":"a","pros":["x"]}]}"#)
            .unwrap_err();
        assert!(err.to_string().contains("missing field `cons`"), "{err}");
    }

    #[test]
    fn empty_pros_is_rejected_by_validate() {
        let q = parse(
            r#"{"context":"c","question":"q","options":[{"label":"a","pros":[],"cons":["x"]}]}"#,
        )
        .unwrap();
        assert_eq!(
            q.validate().unwrap_err(),
            "options[0].pros must have at least one item"
        );
    }

    #[test]
    fn blank_con_item_is_rejected_by_validate() {
        let q = parse(
            r#"{"context":"c","question":"q","options":[{"label":"a","pros":["x"],"cons":["  "]}]}"#,
        )
        .unwrap();
        assert_eq!(
            q.validate().unwrap_err(),
            "options[0].cons[0] must not be blank"
        );
    }

    #[test]
    fn blank_label_is_rejected_by_validate() {
        let q = parse(
            r#"{"context":"c","question":"q","options":[{"label":"","pros":["x"],"cons":["y"]}]}"#,
        )
        .unwrap();
        assert_eq!(
            q.validate().unwrap_err(),
            "options[0].label must not be blank"
        );
    }

    #[test]
    fn unknown_field_is_rejected_by_serde() {
        let err = parse(r#"{"context":"c","question":"q","options":[],"status":"answered"}"#)
            .unwrap_err();
        assert!(err.to_string().contains("unknown field"), "{err}");
    }

    #[test]
    fn blank_context_and_question_are_rejected() {
        let q = parse(r#"{"context":" ","question":"q","options":[]}"#).unwrap();
        assert_eq!(q.validate().unwrap_err(), "context must not be blank");
        let q = parse(r#"{"context":"c","question":"","options":[]}"#).unwrap();
        assert_eq!(q.validate().unwrap_err(), "question must not be blank");
    }

    #[test]
    fn zero_options_is_accepted() {
        let q = parse(r#"{"context":"c","question":"q","options":[]}"#).unwrap();
        assert_eq!(q.validate(), Ok(()));
    }

    #[test]
    fn answer_serialises_with_kind_tag() {
        let choice = Answer::Choice {
            index: 1,
            label: "B".into(),
        };
        assert_eq!(
            serde_json::to_string(&choice).unwrap(),
            r#"{"kind":"option","index":1,"label":"B"}"#
        );
        let free = Answer::FreeText { text: "t".into() };
        assert_eq!(
            serde_json::to_string(&free).unwrap(),
            r#"{"kind":"free_text","text":"t"}"#
        );
    }

    #[test]
    fn status_serialises_lowercase() {
        assert_eq!(serde_json::to_string(&Status::Posed).unwrap(), r#""posed""#);
        assert_eq!(
            serde_json::from_str::<Status>(r#""answered""#).unwrap(),
            Status::Answered
        );
    }
}
