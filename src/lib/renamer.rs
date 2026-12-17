use crate::helpers::add_padded_numbering;
use crate::models::{DateString, FileType, PhotoMetadata, VideoMetadata};
use anyhow::Context;
use exif::{In, Reader, Tag};
use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::io::BufReader;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DetectedKind {
	Other,
	Photo,
	Video,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RenameOp {
	pub from: PathBuf,
	pub to: PathBuf,
	pub kind: DetectedKind,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RenamePlan {
	pub operations: Vec<RenameOp>,
	pub skipped: Vec<RenameIssue>,
	pub conflicts: Vec<RenameIssue>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RenameIssue {
	pub path: PathBuf,
	pub reason: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RenameReport {
	pub planned: usize,
	pub applied: usize,
	pub skipped: Vec<RenameIssue>,
}

pub trait Renamer {
	/// Detects whether a path points to a photo or a video.
	///
	/// Detection is implemented as:
	/// - magic-bytes detection via `infer` when the file exists and is readable
	/// - fallback to extension-based detection otherwise
	fn detect_kind(&self) -> DetectedKind;

	/// Deterministic, zero-I/O check that classifies this path as a photo based solely on its file extension.
	fn extension_is_photo(&self) -> bool;

	/// Deterministic, zero-I/O check that classifies this path as a video based solely on its file extension.
	fn extension_is_video(&self) -> bool;

	/// Generates a new filename based on its metadata.
	///
	/// # Returns
	/// A formatted filename string, e.g. `YYYY-MM-DD_Photo001.jpg`.
	///
	/// # Errors
	/// Returns an error if the file's date cannot be retrieved.
	fn generate_new_name(&self, file_type: FileType, num: usize) -> anyhow::Result<String>;

	/// Retrieves the original capture date and extension detected from its EXIF metadata.
	///
	/// # Returns
	///
	/// - `Ok(String)` containing the date in `YYYY-MM-DD` format if the date is found.
	/// - `Ok(String)` containing `"NA"` (Not Available) if the EXIF data is unreadable or the tag is absent.
	/// - `Err` if there is a problem.
	///
	/// # Errors
	///
	/// This function will return an error if:
	/// - the file cannot be opened (e.g., the file does not exist or access is denied).
	/// - there is an issue parsing the date from the EXIF metadata (e.g., if the date format is invalid).
	fn get_photo_metadata(&self) -> anyhow::Result<PhotoMetadata>;

	/// Retrieves the creation date and a suitable extension from its container format.
	///
	/// # Returns
	///
	/// - `Ok(String)` containing the date in `YYYY-MM-DD` format if the date is found.
	/// - `Ok(String)` containing `"NA"` (Not Available) if the tag is absent.
	/// - `Err` if there is a problem.
	///
	/// # Errors
	///
	/// Returns an `anyhow::Error` if there is an issue accessing or reading the video file.
	fn get_video_metadata(&self) -> anyhow::Result<VideoMetadata>;

	fn is_hidden(&self) -> bool;

	fn is_photo(&self) -> bool;

	fn is_video(&self) -> bool;

	/// Builds a rename plan without changing the filesystem.
	///
	/// # Errors
	///
	/// Returns an error if the directory cannot be read or a destination cannot be inspected.
	fn plan(&self, file_type: FileType) -> anyhow::Result<RenamePlan>;

	/// Finds duplicate or already occupied destinations in a set of rename operations.
	///
	/// # Errors
	///
	/// Returns an error if an operation refers to a different directory or a destination cannot be inspected.
	fn find_conflicts(&self, operations: &[RenameOp]) -> anyhow::Result<Vec<RenameIssue>>;

	/// Applies a previously generated plan.
	///
	/// # Errors
	///
	/// Returns an error if the plan has conflicts or a filesystem rename fails.
	fn apply(&self, plan: &RenamePlan) -> anyhow::Result<RenameReport>;

	fn to_lowercase_extension(&self) -> Option<String>;
}

impl Renamer for Path {
	fn detect_kind(&self) -> DetectedKind {
		// first try: magic-bytes detection (works even if extension is wrong)
		if let Some(kind) = infer::get_from_path(self).ok().flatten() {
			let mime = kind.mime_type();
			if mime.starts_with("image/") {
				return DetectedKind::Photo;
			}
			if mime.starts_with("video/") {
				return DetectedKind::Video;
			}
		}

		// fallback: extension-based detection
		if self.extension_is_photo() {
			return DetectedKind::Photo;
		}
		if self.extension_is_video() {
			return DetectedKind::Video;
		}

		DetectedKind::Other
	}

	fn extension_is_photo(&self) -> bool {
		matches!(
			self.extension()
				.and_then(OsStr::to_str)
				.map(str::to_ascii_lowercase)
				.as_deref(),
			Some("heic" | "jpg" | "jpeg" | "png")
		)
	}

	fn extension_is_video(&self) -> bool {
		matches!(
			self.extension()
				.and_then(OsStr::to_str)
				.map(str::to_ascii_lowercase)
				.as_deref(),
			Some("avi" | "mov" | "mp4")
		)
	}

	fn generate_new_name(&self, file_type: FileType, num: usize) -> anyhow::Result<String> {
		let (taken_date, detected_extension) = match file_type {
			FileType::Photo => {
				let metadata = self.get_photo_metadata()?;
				(metadata.capture_date, metadata.extension)
			}
			FileType::Video => {
				let metadata = self.get_video_metadata()?;
				(metadata.creation_date, metadata.extension)
			}
			FileType::All => unreachable!("\"All\" should not be passed here"),
		};

		let number = add_padded_numbering(3, num);
		let extension = detected_extension
			.or_else(|| self.to_lowercase_extension())
			.unwrap_or_default();

		Ok(format!("{taken_date}_{file_type:?}{number}.{extension}"))
	}

	fn get_photo_metadata(&self) -> anyhow::Result<PhotoMetadata> {
		let file =
			fs::File::open(self).with_context(|| format!("Failed to open '{}' for EXIF data", self.display()))?;
		let mut buf_reader = BufReader::new(&file);
		let exif_reader = Reader::new();

		let capture_date = if let Ok(exif_data) = exif_reader.read_from_container(&mut buf_reader) {
			exif_data
				.get_field(Tag::DateTimeOriginal, In::PRIMARY)
				.map_or_else(
					|| {
						log::warn!("Missing DateTimeOriginal tag: {}", self.display());
						Ok("NA".to_string())
					},
					|field| {
						let value = field.display_value().with_unit(&exif_data);
						DateString::parse_and_format(&value.to_string())
					},
				)?
		} else {
			log::warn!("Unable to read EXIF data from: {}", self.display());
			"NA".to_string()
		};

		let detected_extension = infer::get_from_path(self)
			.ok()
			.flatten()
			.filter(|kind| kind.mime_type().starts_with("image/"))
			.map(|kind| kind.extension().to_string());
		let original_extension = self.to_lowercase_extension();

		let extension = match detected_extension {
			Some(extension) if extension == "heif" && original_extension.as_deref() == Some("heic") => {
				original_extension
			}
			Some(extension) => Some(extension),
			None => original_extension,
		};

		Ok(PhotoMetadata {
			capture_date,
			extension,
		})
	}

	fn get_video_metadata(&self) -> anyhow::Result<VideoMetadata> {
		let context = ffmpeg_next::format::input(self)
			.with_context(|| format!("Failed to open '{}' with FFmpeg", self.display()))?;

		let creation_date = context.metadata().get("creation_time").map_or_else(
			|| {
				log::warn!("Missing creation_time tag: {}", self.display());
				Ok("NA".to_string())
			},
			DateString::parse_and_format,
		)?;

		let format = context.format();
		let extensions = format.extensions();
		let brand_extension = context
			.metadata()
			.get("major_brand")
			.and_then(|brand| match brand {
				"qt  " => Some("mov"),
				"isom" | "iso2" | "mp41" | "mp42" | "avc1" | "M4V " => Some("mp4"),
				_ => None,
			})
			.filter(|brand_extension| {
				extensions
					.iter()
					.any(|extension| extension.eq_ignore_ascii_case(brand_extension))
			});
		let current_extension = self
			.extension()
			.and_then(OsStr::to_str)
			.map(str::to_ascii_lowercase);

		let extension = current_extension
			.filter(|current| {
				extensions
					.iter()
					.any(|extension| extension.eq_ignore_ascii_case(current))
			})
			.or_else(|| brand_extension.map(str::to_string))
			.or_else(|| {
				extensions
					.first()
					.map(|extension| extension.to_ascii_lowercase())
			});

		Ok(VideoMetadata {
			creation_date,
			extension,
		})
	}

	fn is_hidden(&self) -> bool {
		self.file_name()
			.and_then(|n| n.to_str())
			.is_some_and(|n| n.starts_with('.'))
	}

	fn is_photo(&self) -> bool {
		self.detect_kind() == DetectedKind::Photo
	}

	fn is_video(&self) -> bool {
		self.detect_kind() == DetectedKind::Video
	}

	fn find_conflicts(&self, operations: &[RenameOp]) -> anyhow::Result<Vec<RenameIssue>> {
		let mut destinations = HashSet::with_capacity(operations.len());
		let mut conflicts = Vec::new();

		for operation in operations {
			anyhow::ensure!(
				operation.from.parent() == Some(self) && operation.to.parent() == Some(self),
				"Rename operation is outside directory '{}'",
				self.display()
			);
			if !destinations.insert(operation.to.clone()) {
				conflicts.push(RenameIssue {
					path: operation.to.clone(),
					reason: "multiple operations have the same destination".to_string(),
				});
			}

			if operation.from != operation.to {
				match fs::symlink_metadata(&operation.to) {
					Ok(_) => conflicts.push(RenameIssue {
						path: operation.to.clone(),
						reason: "destination already exists".to_string(),
					}),
					Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
					Err(error) => {
						return Err(error).with_context(|| {
							format!("Failed to inspect rename destination '{}'", operation.to.display())
						});
					}
				}
			}
		}
		Ok(conflicts)
	}

	fn plan(&self, file_type: FileType) -> anyhow::Result<RenamePlan> {
		// collect all entries, filter only valid files
		let mut entries: Vec<(PathBuf, DetectedKind)> = fs::read_dir(self)
			.with_context(|| {
				format!(
					"Failed to read directory '{}' (file_type={file_type:?})",
					self.display()
				)
			})?
			.filter_map(|entry| match entry {
				Ok(entry) => Some(entry.path()),
				Err(err) => {
					log::warn!(
						"Skipping directory entry in '{}' due to an I/O error: {err}",
						self.display()
					);
					None
				}
			})
			.filter(|file_path| file_path.is_file() && !file_path.is_hidden())
			.filter_map(|file_path| {
				let kind = file_path.detect_kind();
				if kind == DetectedKind::Other {
					log::debug!("Skipping unsupported file type: {}", file_path.display());
					return None;
				}

				let matches_requested = match file_type {
					FileType::Photo => kind == DetectedKind::Photo,
					FileType::Video => kind == DetectedKind::Video,
					FileType::All => matches!(kind, DetectedKind::Photo | DetectedKind::Video),
				};

				// ignore the file if its detected kind doesn't match the requested CLI filter
				if !matches_requested {
					log::debug!(
						"Skipping file due to type mismatch: requested={file_type:?}, detected={kind:?}, path={}",
						file_path.display()
					);
					return None;
				}

				matches_requested.then_some((file_path, kind))
			})
			.collect();

		// sort by current file name
		entries.sort_by_key(|(path, _)| path.file_name().map(ToOwned::to_owned));

		let mut img_counter = 1;
		let mut vid_counter = 1;
		let mut operations = Vec::with_capacity(entries.len());
		let mut skipped = Vec::new();

		for (file_path, kind) in entries {
			let (rename_as, counter) = match (file_type, kind) {
				(FileType::Photo | FileType::All, DetectedKind::Photo) => (FileType::Photo, img_counter),
				(FileType::Video | FileType::All, DetectedKind::Video) => (FileType::Video, vid_counter),
				_ => continue,
			};

			let new_name = match file_path.generate_new_name(rename_as, counter) {
				Ok(name) => name,
				Err(error) => {
					log::warn!(
						"Skipping '{}' because metadata could not be read: {error:#}",
						file_path.display()
					);
					skipped.push(RenameIssue {
						path: file_path,
						reason: format!("{error:#}"),
					});
					continue;
				}
			};

			match kind {
				DetectedKind::Photo => img_counter += 1,
				DetectedKind::Video => vid_counter += 1,
				DetectedKind::Other => unreachable!("unsupported files are filtered before planning"),
			}

			let parent = file_path.parent().unwrap_or_else(|| Self::new("."));
			let to = parent.join(new_name);

			operations.push(RenameOp {
				from: file_path,
				to,
				kind,
			});
		}

		let conflicts = self.find_conflicts(&operations)?;

		Ok(RenamePlan {
			operations,
			skipped,
			conflicts,
		})
	}

	fn apply(&self, plan: &RenamePlan) -> anyhow::Result<RenameReport> {
		let conflicts = self.find_conflicts(&plan.operations)?;

		if !conflicts.is_empty() {
			let details = conflicts
				.iter()
				.map(|conflict| format!("'{}': {}", conflict.path.display(), conflict.reason))
				.collect::<Vec<_>>()
				.join(", ");
			anyhow::bail!("Cannot apply rename plan due to conflicts: {details}");
		}

		let mut applied = 0;
		for operation in &plan.operations {
			if operation.from == operation.to {
				continue;
			}

			// on Unix, fs::rename replaces an existing destination, so the pre-flight plan above must reject collisions first
			fs::rename(&operation.from, &operation.to).with_context(|| {
				format!(
					"Failed to rename file '{}' -> '{}'",
					operation.from.display(),
					operation.to.display()
				)
			})?;
			applied += 1;
		}

		Ok(RenameReport {
			planned: plan.operations.len(),
			applied,
			skipped: plan.skipped.clone(),
		})
	}

	fn to_lowercase_extension(&self) -> Option<String> {
		self.extension()
			.and_then(OsStr::to_str)
			.map(str::to_lowercase)
	}
}

#[cfg(test)]
mod tests {
	use crate::renamer::Renamer;
	use std::path::Path;
	use test_case::test_case;

	#[test_case("/random/directory/file.HEIC", true)]
	#[test_case("file.jpg", true)]
	#[test_case("/random/directory/file.GIF", false)]
	#[test_case("/random/directory/file.pdf", false)]
	fn test_is_photo(path_str: &str, expected: bool) {
		let path = Path::new(path_str);
		assert_eq!(path.is_photo(), expected, "Unexpected result for: {path_str}");
	}

	#[test_case("/random/directory/file.mp4", true)]
	#[test_case("file.MOV", true)]
	#[test_case("/random/directory/file.PNG", false)]
	#[test_case("filetxt", false)]
	fn test_is_video(path_str: &str, expected: bool) {
		let path = Path::new(path_str);
		assert_eq!(path.is_video(), expected, "Unexpected result for: {path_str}");
	}

	#[test_case("/random/directory/IMG_1234.HEIC", Some("heic"); "uppercase extension")]
	#[test_case("/path/avideo.mov", Some("mov"); "lowercase extension")]
	#[test_case("file", None; "no extension")]
	fn test_to_lowercase_extension(path_str: &str, expected: Option<&str>) {
		let path = Path::new(path_str);
		assert_eq!(path.to_lowercase_extension().as_deref(), expected);
	}
}
