use nomen::models::FileType;
use nomen::renamer::{DetectedKind, Renamer};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use test_case::test_case;

/// Generate fake video files: `ffmpeg -f lavfi -i color=c=black:s=320x240:d=1 -c:v prores_ks -profile:v 0 tests/data/file.mov`.\
/// Add metadata: `ffmpeg -i tests/data/another.mp4 -metadata creation_time="2025-09-27T08:00:00Z" -codec copy tests/data/file.mp4`.
#[test_case("tests/data/video_with_creation_time.mp4", "2025-09-27" ; "with creation_time")]
#[test_case("tests/data/video_without_creation_time.mov", "NA" ; "without creation_time")]
fn test_get_video_metadata_date(path_str: &str, expected: &str) {
	let path = Path::new(path_str);
	let date = path.get_video_metadata().unwrap().creation_date;
	assert_eq!(date, expected);
}

/// Generate fake image files: `ffmpeg -f lavfi -i color=c=white:s=1x1:d=1 tests/data/file.jpg`.\
/// Add metadata: `exiftool -DateTimeOriginal="2025:09:27 08:00:00" tests/data/file.jpg`.
#[test_case("tests/data/photo_with_exif.jpg", "2025-09-27" ; "with creation_time")]
#[test_case("tests/data/photo_without_exif.png", "NA" ; "without creation_time")]
fn test_get_photo_metadata_date(path_str: &str, expected: &str) {
	let path = Path::new(path_str);
	let date = path.get_photo_metadata().unwrap().capture_date;
	assert_eq!(date, expected);
}

#[test_case("tests/data/photo_with_exif.jpg", true, false ; "photo file")]
#[test_case("tests/data/video_with_creation_time.mp4", false, true ; "video file")]
fn test_file_type_detection(path_str: &str, expected_photo: bool, expected_video: bool) {
	let path = Path::new(path_str);
	assert_eq!(path.is_photo(), expected_photo, "is_photo failed for {}", path_str);
	assert_eq!(path.is_video(), expected_video, "is_video failed for {}", path_str);
}

#[test_case("tests/data/photo_with_exif.jpg", FileType::Photo, 1, "2025-09-27_Photo001.jpg"; "photo file")]
fn test_generate_new_name(path_str: &str, file_type: FileType, num: usize, expected: &str) {
	let path = Path::new(path_str);
	let name = path.generate_new_name(file_type, num).unwrap();
	assert_eq!(name, expected);
}

#[test_case("tests/data/actually_photo.mp4", true, false, DetectedKind::Photo; "photo content, video extension")]
#[test_case("tests/data/actually_video.jpg", false, true, DetectedKind::Video; "video content, photo extension")]
fn test_detect_kind_ignores_wrong_extension(
	path_str: &str,
	expected_ext_video: bool,
	expected_ext_photo: bool,
	expected_kind: DetectedKind,
) {
	let path = Path::new(path_str);
	assert_eq!(path.extension_is_video(), expected_ext_video);
	assert_eq!(path.extension_is_photo(), expected_ext_photo);
	assert_eq!(path.detect_kind(), expected_kind);
}

struct TestDirectory(PathBuf);

impl TestDirectory {
	fn new() -> Self {
		static NEXT_ID: AtomicU64 = AtomicU64::new(0);
		loop {
			let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
			let path = std::env::temp_dir().join(format!("nomen-test-{}-{id}", std::process::id()));
			match fs::create_dir(&path) {
				Ok(()) => return Self(path),
				Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
				Err(error) => panic!("create temporary test directory: {error}"),
			}
		}
	}
}

impl Drop for TestDirectory {
	fn drop(&mut self) {
		let _ = fs::remove_dir_all(&self.0);
	}
}

#[test]
fn apply_must_not_overwrite_an_existing_destination() {
	let directory = TestDirectory::new();
	let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
	let source = directory.0.join("source.jpg");
	let destination = directory.0.join("2025-09-27_Photo001.jpg");
	fs::copy(data.join("photo_with_exif.jpg"), &source).expect("copy photo fixture");
	fs::copy(data.join("actually_video.jpg"), &destination).expect("copy video fixture");
	let original_destination = fs::read(&destination).expect("read destination before rename");

	// create a rename plan
	let plan = directory
		.0
		.as_path()
		.plan(FileType::Photo)
		.expect("create rename plan");

	// only the photo should be selected (file-type filter above)
	assert_eq!(plan.operations.len(), 1);
	// the photo's generated name collides with the existing video file
	assert_eq!(plan.operations[0].to, destination);
	// dry-run planning reports the collision without changing either file
	assert_eq!(plan.conflicts.len(), 1);
	assert_eq!(plan.conflicts[0].path, destination);

	// attempt to apply the rename plan
	let result = directory.0.as_path().apply(&plan);

	// a collision must be rejected instead of silently replacing the destination
	assert!(result.is_err(), "applying a plan must reject an occupied destination");
	// rejecting the rename must leave the source photo in its original location
	assert!(source.exists(), "the original photo must remain in place");

	// the pre-existing video must retain its original contents
	assert_eq!(
		fs::read(&destination).expect("read destination after rejected rename"),
		original_destination,
		"the existing destination must remain unchanged"
	);
}

#[test]
fn mixed_media_plan_is_a_dry_run_until_applied() {
	let directory = TestDirectory::new();
	let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
	let photo = directory.0.join("photo.jpg");
	let video = directory.0.join("video.mp4");
	let photo_destination = directory.0.join("2025-09-27_Photo001.jpg");
	let video_destination = directory.0.join("2025-09-27_Video001.mp4");
	fs::copy(data.join("photo_with_exif.jpg"), &photo).expect("copy photo fixture");
	fs::copy(data.join("video_with_creation_time.mp4"), &video).expect("copy video fixture");

	let plan = directory
		.0
		.as_path()
		.plan(FileType::All)
		.expect("create mixed-media rename plan");

	// the plan should include one photo and one video with their independently numbered names
	assert_eq!(plan.operations.len(), 2);
	assert!(plan.conflicts.is_empty());
	assert!(plan.skipped.is_empty());
	assert!(
		plan.operations
			.iter()
			.any(|operation| operation.to == photo_destination)
	);
	assert!(
		plan.operations
			.iter()
			.any(|operation| operation.to == video_destination)
	);

	// planning is the dry-run step: it must leave sources in place and create no destinations
	assert!(photo.exists());
	assert!(video.exists());
	assert!(!photo_destination.exists());
	assert!(!video_destination.exists());

	let report = directory
		.0
		.as_path()
		.apply(&plan)
		.expect("apply mixed-media rename plan");

	// applying the plan should move both files and report both successful renames
	assert_eq!(report.planned, 2);
	assert_eq!(report.applied, 2);
	assert!(!photo.exists());
	assert!(!video.exists());
	assert!(photo_destination.exists());
	assert!(video_destination.exists());
}

#[test]
fn renaming_files_with_wrong_extensions_uses_detected_extensions() {
	let directory = TestDirectory::new();
	let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
	let photo = directory.0.join("mislabelled-photo.mp4");
	let video = directory.0.join("mislabelled-video.jpg");
	fs::copy(data.join("actually_photo.mp4"), &photo).expect("copy photo with video extension");
	fs::copy(data.join("actually_video.jpg"), &video).expect("copy video with photo extension");

	let photo_metadata = photo.get_photo_metadata().expect("read photo metadata");
	let video_metadata = video.get_video_metadata().expect("read video metadata");
	let photo_extension = photo_metadata.extension.expect("detect photo extension");
	let video_extension = video_metadata.extension.expect("detect video extension");

	// the fixtures' content identifies these formats despite their deliberately incorrect suffixes
	assert_eq!(photo_extension, "jpg");
	assert_eq!(video_extension, "mp4");

	let plan = directory
		.0
		.as_path()
		.plan(FileType::All)
		.expect("plan renames for mislabeled media");
	assert_eq!(plan.operations.len(), 2);
	assert!(plan.conflicts.is_empty());
	assert!(plan.skipped.is_empty());

	let photo_operation = plan
		.operations
		.iter()
		.find(|operation| operation.from == photo)
		.expect("find photo operation");
	let video_operation = plan
		.operations
		.iter()
		.find(|operation| operation.from == video)
		.expect("find video operation");

	// each planned destination must use the extension detected from the file content
	let photo_destination = photo_operation.to.clone();
	let video_destination = video_operation.to.clone();
	assert_eq!(
		photo_destination.extension().and_then(|ext| ext.to_str()),
		Some(photo_extension.as_str())
	);
	assert_eq!(
		video_destination.extension().and_then(|ext| ext.to_str()),
		Some(video_extension.as_str())
	);
	// planning is still a dry run: must leave both mislabeled sources untouched
	assert!(photo.exists());
	assert!(video.exists());
	assert!(!photo_destination.exists());
	assert!(!video_destination.exists());

	directory
		.0
		.as_path()
		.apply(&plan)
		.expect("apply corrected-extension renames");
	// applying the plan moves the original files to the destinations with corrected suffixes
	assert!(!photo.exists());
	assert!(!video.exists());
	assert!(photo_destination.exists());
	assert!(video_destination.exists());

	// check that the contents of the moved files match the original files
	assert_eq!(
		fs::read(&photo_destination).unwrap(),
		fs::read(data.join("actually_photo.mp4")).unwrap()
	);
	assert_eq!(
		fs::read(&video_destination).unwrap(),
		fs::read(data.join("actually_video.jpg")).unwrap()
	);
}
