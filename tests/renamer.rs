use nomen::models::FileType;
use nomen::renamer::{DetectedKind, Renamer};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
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
		let unique = SystemTime::now()
			.duration_since(UNIX_EPOCH)
			.expect("system clock is before UNIX epoch")
			.as_nanos();
		let path = std::env::temp_dir().join(format!("nomen-test-{}-{unique}", std::process::id()));
		fs::create_dir(&path).expect("create temporary test directory");
		Self(path)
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
	// the photo's generated name collides with the existing video file.
	assert_eq!(plan.operations[0].to, destination);
	// dry-run planning reports the collision without changing either file.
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
