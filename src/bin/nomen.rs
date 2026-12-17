use anyhow::Context;
use clap::Parser;
use nomen::models::{Args, FileType, RunMode};
use nomen::renamer::{RenamePlan, RenameReport, Renamer};
use std::io::{self, IsTerminal, Write};
use std::path::Path;

fn main() -> anyhow::Result<()> {
	env_logger::init();

	let args = Args::parse();
	log::debug!("Input: {args:?}");

	// initialize FFmpeg only when needed
	if matches!(args.file_type, FileType::All | FileType::Video) {
		log::trace!("Initializing FFmpeg...");
		ffmpeg_next::init().context("Failed to initialize FFmpeg")?;
	} else {
		log::trace!("Skipping FFmpeg initialization...");
	}

	let plan = args.directory.plan(args.file_type).with_context(|| {
		format!(
			"Failed to plan changes for '{}' (file_type={:?})",
			args.directory.display(),
			args.file_type
		)
	})?;

	let run_mode = if args.dry_run {
		println!("🦺 Dry run enabled: no changes will be applied.");
		RunMode::DryRun
	} else if args.force {
		println!("🚨 Force mode enabled: applying changes without confirmation...");
		RunMode::Apply
	} else if ask_confirmation(&args)? {
		println!("✅ User confirmed: applying changes...");
		RunMode::Apply
	} else {
		println!("⛔ Process aborted: no changes were applied.");
		return Ok(());
	};

	let conflict_count = plan.conflicts.len();
	print_plan(&plan);

	let report = if run_mode.should_apply() {
		args.directory
			.apply(&plan)
			.with_context(|| format!("Failed to apply plan for '{}'", args.directory.display()))?
	} else {
		RenameReport {
			planned: plan.operations.len(),
			applied: 0,
			skipped: plan.skipped,
		}
	};

	for issue in &report.skipped {
		println!("⚠️  Skipped '{}': {}", issue.path.display(), issue.reason);
	}

	if report.planned == 0 {
		if report.skipped.is_empty() {
			println!("\nEmpty folder! No files to process.\n");
		} else {
			println!("\nNo files could be planned for renaming.\n");
		}
	} else {
		println!(
			"\n✅ Process completed: {} file(s) {}, {} skipped, {} conflict(s)",
			report.planned,
			if run_mode.should_apply() {
				"renamed"
			} else {
				"previewed"
			},
			report.skipped.len(),
			conflict_count
		);
	}

	Ok(())
}

fn print_plan(plan: &RenamePlan) {
	if plan.operations.is_empty() && plan.conflicts.is_empty() {
		return;
	}

	if !plan.operations.is_empty() {
		println!("\n| {:^40} | {:^40} |", "CURRENT", "NEW");
		let separator = "=".repeat(40);
		println!("| {separator:<40} | {separator:<40} |");
		for operation in &plan.operations {
			let from = operation
				.from
				.file_name()
				.unwrap_or_default()
				.to_string_lossy();
			let to = operation
				.to
				.file_name()
				.unwrap_or_default()
				.to_string_lossy();
			println!("| {from:<40} | {to:<40} |");
		}
	}
	for conflict in &plan.conflicts {
		println!("⚠️  Conflict at '{}': {}", conflict.path.display(), conflict.reason);
	}
}

fn ask_confirmation(args: &Args) -> anyhow::Result<bool> {
	// make sure to run in an interactive terminal
	if !io::stdin().is_terminal() {
		anyhow::bail!(
			"Refusing to apply changes without confirmation on a non-interactive stdin. Re-run with --force."
		);
	}

	let directory_label = if args.directory == Path::new(".") {
		"the current working directory".to_string()
	} else {
		format!("'{}'", args.directory.display())
	};

	println!(
		"Apply changes in {directory_label} for file types '{:?}'?",
		args.file_type
	);
	print!("Type 'yes' (or 'y') to continue: ");
	io::stdout().flush()?;

	let mut input = String::new();
	io::stdin().read_line(&mut input)?;

	Ok(is_yes(&input))
}

fn is_yes(input: &str) -> bool {
	matches!(input.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

#[cfg(test)]
mod tests {
	use super::is_yes;
	use test_case::test_case;

	#[test_case("yes", true; "yes")]
	#[test_case(" YES ", true; "yes with spaces and caps")]
	#[test_case("y", true; "y")]
	#[test_case("no", false; "no")]
	#[test_case("", false; "empty")]
	#[test_case("boh", false; "wrong string")]
	fn test_is_yes(input: &str, expected: bool) {
		assert_eq!(is_yes(input), expected);
	}
}
