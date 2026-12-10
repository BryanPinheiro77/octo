use std::collections::BTreeMap;

use crate::pwa::protocol::DiffNote;
use crate::queue::MAX_QUEUED_CHARS;

pub const MAX_NOTES: usize = 50;
pub const MAX_NOTE_CHARS: usize = 1000;
pub const MAX_QUOTE_CHARS: usize = 200;

pub fn notes_task(branch: &str, notes: &[DiffNote], summary: &str) -> Result<String, String> {
    if notes.is_empty() && summary.trim().is_empty() {
        return Err("there are no review notes or general observation to send".into());
    }
    if notes.len() > MAX_NOTES {
        return Err(format!("send at most {MAX_NOTES} review notes"));
    }
    if summary.chars().count() > MAX_NOTE_CHARS {
        return Err(format!("the general observation exceeds {MAX_NOTE_CHARS} characters"));
    }
    let mut files: BTreeMap<&str, Vec<&DiffNote>> = BTreeMap::new();
    for note in notes {
        if note.path.trim().is_empty() || note.line == 0 || note.text.trim().is_empty() {
            return Err("each review note needs a path, a positive line number and text".into());
        }
        if note.text.chars().count() > MAX_NOTE_CHARS {
            return Err(format!("a review note exceeds {MAX_NOTE_CHARS} characters"));
        }
        if note.quote.chars().count() > MAX_QUOTE_CHARS {
            return Err(format!("a quoted line exceeds {MAX_QUOTE_CHARS} characters"));
        }
        files.entry(&note.path).or_default().push(note);
    }
    let mut task = format!("Review notes for {branch}:\n");
    for (path, mut notes) in files {
        notes.sort_by_key(|note| note.line);
        task.push_str(&format!("\n{path}\n"));
        for note in notes {
            let removed = if note.old { " (removed)" } else { "" };
            task.push_str(&format!("{path}:{}{removed}\n", note.line));
            if !note.quote.is_empty() {
                task.push_str(&format!("> {}\n", note.quote));
            }
            task.push_str(&format!("{}\n", note.text));
        }
    }
    if !summary.trim().is_empty() {
        task.push_str(&format!("\nGeneral observation:\n{summary}\n"));
    }
    task.push_str("\nResolve each note, run the tests and tell me what changed.");
    if task.chars().count() > MAX_QUEUED_CHARS {
        return Err(format!("the review task exceeds {MAX_QUEUED_CHARS} characters; shorten it or send fewer notes"));
    }
    Ok(task)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(path: &str, line: u32) -> DiffNote {
        DiffNote { path: path.into(), line, old: false, quote: "quoted code".into(), text: "fix this".into() }
    }

    #[test]
    fn groups_files_and_sorts_lines() {
        let task = notes_task("feature", &[note("b.rs", 2), note("a.rs", 8), note("a.rs", 3)], "overall").unwrap();
        assert!(task.find("a.rs:3").unwrap() < task.find("a.rs:8").unwrap());
        assert!(task.find("a.rs:8").unwrap() < task.find("b.rs:2").unwrap());
        assert!(task.contains("> quoted code\nfix this"));
        assert!(task.contains("General observation:\noverall"));
    }

    #[test]
    fn marks_removed_lines_and_accepts_summary_alone() {
        let mut removed = note("a.rs", 4);
        removed.old = true;
        assert!(notes_task("branch", &[removed], "").unwrap().contains("a.rs:4 (removed)"));
        assert!(notes_task("branch", &[], "check this").unwrap().contains("check this"));
        assert!(notes_task("branch", &[], " \n").is_err());
    }

    #[test]
    fn refuses_limits_without_truncating_user_text() {
        let mut item = note("a.rs", 1);
        item.text = "é".repeat(MAX_NOTE_CHARS);
        item.quote = "é".repeat(MAX_QUOTE_CHARS);
        assert!(notes_task("branch", &[item.clone()], &"é".repeat(MAX_NOTE_CHARS)).is_ok());
        assert!(notes_task("branch", &vec![item.clone(); MAX_NOTES + 1], "").is_err());
        assert!(notes_task("branch", &[], &"x".repeat(MAX_NOTE_CHARS + 1)).is_err());
        item.text.push('x');
        assert!(notes_task("branch", &[item.clone()], "").is_err());
        item.text.pop();
        item.quote.push('x');
        assert!(notes_task("branch", &[item.clone()], "").is_err());
        item.quote.pop();
        assert!(notes_task("branch", &vec![item; 4], "").unwrap_err().contains("4000"));
    }
}
