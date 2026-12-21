//! Keep exact authorization material visible, but make common reads easy to scan.
use super::{Result, Value};
use std::io::Write;

fn clean(value: &Value) -> String {
    value
        .as_str()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .collect()
}

fn patch(out: &mut impl Write, text: &str) -> Result<()> {
    for c in text.chars() {
        if !c.is_control() || matches!(c, '\n' | '\t') {
            write!(out, "{c}")?;
        } else {
            write!(out, "{}", c.escape_default())?;
        }
    }
    Ok(())
}

pub(super) fn review(out: &mut impl Write, value: &Value) -> Result<()> {
    // The added file appears in full in the diff. Keep JSON escapes out of the
    // human review, including the interactive prompt before a write.
    if let Some(diff) = value["workflow_diff"].as_str()
        && let Some(mut metadata) = value.as_object().cloned()
    {
        metadata.remove("workflow");
        metadata.remove("workflow_diff");
        serde_json::to_writer_pretty(&mut *out, &metadata)?;
        writeln!(out)?;
        patch(out, diff)?;
    } else {
        serde_json::to_writer_pretty(out, value)?;
    }
    Ok(())
}

pub(super) fn display(out: &mut impl Write, v: &Value) -> Result<bool> {
    if let Some(text) = v["patch"].as_str() {
        patch(out, text)?;
    } else if let Some(rows) = v["projects"].as_array() {
        if rows.is_empty() {
            write!(
                out,
                "No projects available. Start with orchestrator project create NAME."
            )?;
        }
        for r in rows {
            let marker = if r["selected"] == true { "*" } else { " " };
            writeln!(
                out,
                "{marker} {} / {}  {}",
                clean(&r["workspace"]),
                clean(&r["project"]),
                clean(&r["projectId"])
            )?;
        }
    } else if let Some(rows) = v["repositories"].as_array() {
        if rows.is_empty() {
            write!(
                out,
                "No repositories available. Check the GitHub App installation."
            )?;
        }
        for r in rows {
            writeln!(
                out,
                "{}  {}  {}",
                clean(&r["repository"]),
                clean(&r["default_branch"]),
                clean(&r["repository_id"])
            )?;
        }
    } else if v["selection"].is_object() {
        write!(
            out,
            "Selected {} / {}  {}",
            clean(v.get("workspace").unwrap_or_else(|| &v["workspaceId"])),
            clean(&v["project"]),
            clean(&v["selection"]["project"])
        )?;
    } else if v["approvalRequired"] == true
        || (v["state"] == "publication_blocked" && v["review"].is_object())
    {
        writeln!(out, "Review {}", clean(&v["action"]))?;
        review(out, &v["review"])?;
        if v["approvalRequired"] == true {
            write!(
                out,
                "\n{}\n--approve {}",
                clean(&v["next"]),
                clean(&v["approvalDigest"])
            )?;
        } else {
            write!(out, "\nPublication blocked. {}", clean(&v["next"]))?;
        }
    } else {
        return Ok(false);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn displays_patch_lines_without_terminal_commands() -> Result<()> {
        let mut b = Vec::new();
        display(&mut b, &serde_json::json!({"patch":"+foo\n+\u{1b}[2J"}))?;
        assert!(b.starts_with(b"+foo\n+"));
        assert!(!b.contains(&27));
        Ok(())
    }
}
