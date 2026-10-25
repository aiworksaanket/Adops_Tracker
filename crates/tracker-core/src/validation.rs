use std::fmt;

use chrono::NaiveDate;

use crate::model::{Platform, TaskType};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    SubjectLine,
    Platform,
    Minutes,
    TaskType,
    Date,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldError {
    pub task_index: usize,
    pub field: Field,
    pub message: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationFailure {
    pub errors: Vec<FieldError>,
}

impl fmt::Display for ValidationFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, error) in self.errors.iter().enumerate() {
            if index > 0 {
                writeln!(f)?;
            }
            write!(f, "Task {}: {}", error.task_index + 1, error.message)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskInput {
    pub subject_line: String,
    pub platform: String,
    pub minutes: String,
    pub task_type: String,
    pub notes: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditInput {
    pub subject_line: String,
    pub platform: String,
    pub minutes: String,
    pub task_type: String,
    pub notes: String,
    pub work_date: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidTask {
    pub(crate) subject_line: String,
    pub(crate) platform: Platform,
    pub(crate) minutes: u32,
    pub(crate) task_type: TaskType,
    pub(crate) notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidEdit {
    pub(crate) subject_line: String,
    pub(crate) platform: Platform,
    pub(crate) minutes: u32,
    pub(crate) task_type: TaskType,
    pub(crate) notes: Option<String>,
    pub(crate) work_date: NaiveDate,
}

pub(crate) fn validate_task(input: &TaskInput) -> Result<ValidTask, ValidationFailure> {
    let parsed = validate_core(
        &input.subject_line,
        &input.platform,
        &input.minutes,
        &input.task_type,
    );
    if !parsed.errors.is_empty() {
        return Err(ValidationFailure {
            errors: parsed.errors,
        });
    }
    Ok(ValidTask {
        subject_line: parsed.subject_line.expect("subject checked"),
        platform: parsed.platform.expect("platform checked"),
        minutes: parsed.minutes.expect("minutes checked"),
        task_type: parsed.task_type.expect("task type checked"),
        notes: blank_to_none(input.notes.trim()),
    })
}

pub(crate) fn validate_edit(input: &EditInput) -> Result<ValidEdit, ValidationFailure> {
    let mut parsed = validate_core(
        &input.subject_line,
        &input.platform,
        &input.minutes,
        &input.task_type,
    );
    let work_date = NaiveDate::parse_from_str(input.work_date.trim(), "%m-%d-%Y").ok();
    if work_date.is_none() {
        parsed
            .errors
            .push(field_error(Field::Date, "Enter a date as MM-DD-YYYY."));
    }
    if !parsed.errors.is_empty() {
        return Err(ValidationFailure {
            errors: parsed.errors,
        });
    }
    Ok(ValidEdit {
        subject_line: parsed.subject_line.expect("subject checked"),
        platform: parsed.platform.expect("platform checked"),
        minutes: parsed.minutes.expect("minutes checked"),
        task_type: parsed.task_type.expect("task type checked"),
        notes: blank_to_none(input.notes.trim()),
        work_date: work_date.expect("date checked"),
    })
}

struct ParsedFields {
    subject_line: Option<String>,
    platform: Option<Platform>,
    minutes: Option<u32>,
    task_type: Option<TaskType>,
    errors: Vec<FieldError>,
}

fn validate_core(
    subject_line: &str,
    platform: &str,
    minutes: &str,
    task_type: &str,
) -> ParsedFields {
    let mut errors = Vec::new();
    let subject = {
        let trimmed = subject_line.trim();
        if trimmed.is_empty() {
            errors.push(field_error(Field::SubjectLine, "Enter a subject line."));
            None
        } else {
            Some(trimmed.to_string())
        }
    };
    let platform = match Platform::parse(platform.trim()) {
        Some(value) => Some(value),
        None => {
            errors.push(field_error(Field::Platform, "Choose a platform."));
            None
        }
    };
    let minutes = match parse_minutes(minutes) {
        Some(value) => Some(value),
        None => {
            errors.push(field_error(
                Field::Minutes,
                "Enter minutes as a whole number greater than zero.",
            ));
            None
        }
    };
    let task_type = match TaskType::parse(task_type.trim()) {
        Some(value) => Some(value),
        None => {
            errors.push(field_error(Field::TaskType, "Choose a task type."));
            None
        }
    };
    ParsedFields {
        subject_line: subject,
        platform,
        minutes,
        task_type,
        errors,
    }
}

fn field_error(field: Field, message: &'static str) -> FieldError {
    FieldError {
        task_index: 0,
        field,
        message,
    }
}

fn parse_minutes(value: &str) -> Option<u32> {
    let trimmed = value.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let parsed = trimmed.parse::<u32>().ok()?;
    if parsed == 0 {
        None
    } else {
        Some(parsed)
    }
}

fn blank_to_none(value: &str) -> Option<String> {
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(minutes: &str) -> TaskInput {
        TaskInput {
            subject_line: " Campaign_A ".to_string(),
            platform: "DV360".to_string(),
            minutes: minutes.to_string(),
            task_type: "QA".to_string(),
            notes: "  ".to_string(),
        }
    }

    #[test]
    fn valid_task_trims_the_subject_and_drops_blank_notes() {
        let task = validate_task(&input("15")).expect("valid");
        assert_eq!(task.subject_line, "Campaign_A");
        assert_eq!(task.minutes, 15);
        assert_eq!(task.notes, None);
        assert_eq!(task.platform, Platform::Dv360);
        assert_eq!(task.task_type, TaskType::Qa);
    }

    #[test]
    fn zero_blank_and_non_numeric_minutes_are_rejected() {
        for minutes in ["0", "", "  ", "-5", "1.5", "15min", "+15"] {
            let error = validate_task(&input(minutes)).expect_err(minutes);
            assert_eq!(error.errors[0].field, Field::Minutes);
        }
    }

    #[test]
    fn notes_can_stay_blank_and_a_real_note_is_kept() {
        let mut task = input("10");
        task.notes = "Meta".to_string();
        let valid = validate_task(&task).expect("valid");
        assert_eq!(valid.notes.as_deref(), Some("Meta"));
        assert_eq!(valid.platform.as_str(), "DV360");
    }

    #[test]
    fn each_invalid_field_is_named() {
        let task = TaskInput {
            subject_line: " ".to_string(),
            platform: "Meta".to_string(),
            minutes: "0".to_string(),
            task_type: "".to_string(),
            notes: String::new(),
        };
        let error = validate_task(&task).expect_err("invalid");
        let fields: Vec<_> = error.errors.iter().map(|item| item.field).collect();
        assert_eq!(
            fields,
            vec![
                Field::SubjectLine,
                Field::Platform,
                Field::Minutes,
                Field::TaskType
            ]
        );
    }
}
