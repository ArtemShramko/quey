//! One JSON file per question under `<root>/.quey/questions/`.
//!
//! `ask` reserves an id with `create_new`, writes a temp file and renames it
//! over the reservation. The TUI answers by rewriting the file the same way.
//! Readers skip zero-length files (a reservation or a dropped question).

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::model::{Answer, NewQuestion, Question, Status};

pub const QUEUE_DIR: &str = ".quey";
pub const QUESTIONS_DIR: &str = "questions";
/// Taken by `answer` and `drop`. Not a question file, so listings skip it.
const LOCK_FILE: &str = ".lock";

#[derive(Debug)]
pub enum StoreError {
    Io(io::Error),
    Json(serde_json::Error),
    Invalid(String),
    NotFound(String),
    AlreadyAnswered(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Io(e) => write!(f, "I/O error: {e}"),
            StoreError::Json(e) => write!(f, "JSON error: {e}"),
            StoreError::Invalid(m) => write!(f, "{m}"),
            StoreError::NotFound(id) => write!(f, "no question with id {id}"),
            StoreError::AlreadyAnswered(id) => write!(f, "{id} is already answered"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<io::Error> for StoreError {
    fn from(e: io::Error) -> Self {
        StoreError::Io(e)
    }
}

impl From<serde_json::Error> for StoreError {
    fn from(e: serde_json::Error) -> Self {
        StoreError::Json(e)
    }
}

/// A file in the queue directory that could not be read as a question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadError {
    pub path: PathBuf,
    pub message: String,
}

pub type Loaded = Result<Question, LoadError>;

pub struct Store {
    root: PathBuf,
    dir: PathBuf,
}

impl Store {
    /// Resolves the queue root: explicit `-C`/`--dir`, else `QUEY_DIR`, else
    /// the nearest ancestor containing `.quey/questions` (stopping before
    /// `$HOME`), else the current working directory. An explicit root must
    /// exist, so a typo cannot start a queue nobody reads.
    pub fn resolve(explicit: Option<&Path>) -> io::Result<Store> {
        let from_env = std::env::var_os("QUEY_DIR").filter(|v| !v.is_empty());
        if let Some(root) = explicit.or(from_env.as_deref().map(Path::new)) {
            if !root.is_dir() {
                let message = format!("no such directory: {}", root.display());
                return Err(io::Error::new(io::ErrorKind::NotFound, message));
            }
            return Ok(Self::open(root));
        }
        let cwd = std::env::current_dir()?;
        Self::discover(&cwd, std::env::home_dir().as_deref())
    }

    /// Walks up from `cwd` to the nearest existing `.quey/questions`, stopping
    /// before `home` (where `~/.quey/usage/` lives). Falls back to `cwd`.
    pub fn discover(cwd: &Path, home: Option<&Path>) -> io::Result<Store> {
        let home = home.map(canonical);
        let mut cur = canonical(cwd);
        loop {
            // An inaccessible inner queue must never redirect a write to its parent.
            let path = cur.join(QUEUE_DIR).join(QUESTIONS_DIR);
            match fs::metadata(&path) {
                Ok(meta) if meta.is_dir() => return Ok(Self::open(cur)),
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::NotADirectory,
                        path.display().to_string(),
                    ));
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            if home.as_deref() == Some(cur.as_path()) {
                break;
            }
            let Some(parent) = cur.parent() else {
                break;
            };
            if home.as_deref() == Some(parent) {
                break;
            }
            cur = parent.to_path_buf();
        }
        Ok(Self::open(cwd))
    }

    /// Queue under `root`. Nothing is created until the first `create`.
    pub fn open(root: impl AsRef<Path>) -> Store {
        let root = root.as_ref().to_path_buf();
        let dir = root.join(QUEUE_DIR).join(QUESTIONS_DIR);
        Store { root, dir }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Validates, allocates the next id and writes the question.
    pub fn create(&self, new: NewQuestion) -> Result<Question, StoreError> {
        new.validate().map_err(StoreError::Invalid)?;
        fs::create_dir_all(&self.dir)?;
        let (id, reservation) = self.reserve_id()?;
        drop(reservation);
        let question = Question::new(id.clone(), new, now());
        if let Err(e) = self.write_atomic(&question) {
            let _ = fs::remove_file(self.path_for(&id));
            return Err(e);
        }
        Ok(question)
    }

    /// All questions, oldest first. Unreadable files come back as `Err` so a
    /// caller can show them instead of failing the whole listing.
    pub fn list(&self) -> io::Result<Vec<Loaded>> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut files: Vec<(u64, PathBuf)> = Vec::new();
        for entry in entries {
            let entry = entry?;
            if let Some(n) = parse_id(&entry.file_name().to_string_lossy()) {
                files.push((n, entry.path()));
            }
        }
        files.sort_by_key(|(n, _)| *n);
        Ok(files
            .into_iter()
            .filter_map(|(_, path)| load(&path))
            .collect())
    }

    /// Empties an unanswered question's file, so its id is never used again.
    /// Refuses if already answered.
    pub fn drop_posed(&self, id: &str) -> Result<(), StoreError> {
        let _lock = self.lock(id)?;
        if self.get(id)?.is_answered() {
            return Err(StoreError::AlreadyAnswered(id.to_string()));
        }
        // Replace the directory entry so a linked copy keeps its contents.
        tempfile::NamedTempFile::new_in(&self.dir)?
            .persist(self.path_for(id))
            .map_err(|e| e.error)?;
        Ok(())
    }

    pub fn get(&self, id: &str) -> Result<Question, StoreError> {
        if !is_valid_id(id) {
            return Err(StoreError::NotFound(id.to_string()));
        }
        let bytes = match fs::read(self.path_for(id)) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(StoreError::NotFound(id.to_string()));
            }
            Err(e) => return Err(e.into()),
        };
        if bytes.is_empty() {
            return Err(StoreError::NotFound(id.to_string()));
        }
        decode(&bytes, id)
    }

    /// Records the human's answer. A question is answered once.
    pub fn answer(&self, id: &str, answer: Answer) -> Result<Question, StoreError> {
        let _lock = self.lock(id)?;
        let mut question = self.get(id)?;
        if question.status == Status::Answered {
            return Err(StoreError::AlreadyAnswered(id.to_string()));
        }
        if let Answer::Choice { index, .. } = &answer
            && *index >= question.options.len()
        {
            return Err(StoreError::Invalid(format!(
                "{id} has {} options, index {index} is out of range",
                question.options.len()
            )));
        }
        question.answer = Some(answer);
        question.answered_at = Some(now());
        question.status = Status::Answered;
        self.write_atomic(&question)?;
        Ok(question)
    }

    /// Holds the queue's lock until dropped, so two writers cannot both find
    /// `id` posed and both write it. A lock file this user cannot write, such
    /// as one another user made, is opened for reading instead; NFS needs a
    /// writable handle, so that is tried first.
    fn lock(&self, id: &str) -> Result<File, StoreError> {
        let path = self.dir.join(LOCK_FILE);
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .or_else(|e| match e.kind() {
                io::ErrorKind::PermissionDenied => File::open(&path),
                _ => Err(e),
            });
        let file = match file {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(StoreError::NotFound(id.to_string()));
            }
            Err(e) => return Err(e.into()),
        };
        file.lock()?;
        Ok(file)
    }

    fn path_for(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    /// Creates the next free `<id>.json` exclusively, so two `ask`s running at
    /// once get different ids. The empty file is replaced by `write_atomic`.
    fn reserve_id(&self) -> Result<(String, File), StoreError> {
        let mut n = self.highest_id()? + 1;
        loop {
            let id = format_id(n);
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(self.path_for(&id))
            {
                Ok(file) => return Ok((id, file)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => n += 1,
                Err(e) => return Err(e.into()),
            }
        }
    }

    fn highest_id(&self) -> io::Result<u64> {
        let mut max = 0;
        for entry in fs::read_dir(&self.dir)? {
            if let Some(n) = parse_id(&entry?.file_name().to_string_lossy()) {
                max = max.max(n);
            }
        }
        Ok(max)
    }

    fn write_atomic(&self, question: &Question) -> Result<(), StoreError> {
        let final_path = self.path_for(&question.id);
        let tmp_path = self
            .dir
            .join(format!("{}.json.tmp{}", question.id, std::process::id()));
        let mut json = serde_json::to_vec_pretty(question)?;
        json.push(b'\n');
        {
            let mut file = File::create(&tmp_path)?;
            file.write_all(&json)?;
            file.sync_all()?;
        }
        fs::rename(&tmp_path, &final_path)?;
        Ok(())
    }
}

/// The TUI identifies a row by its stored id. Never let a renamed file
/// redirect an answer to the question in another row.
fn decode(bytes: &[u8], id: &str) -> Result<Question, StoreError> {
    let question: Question = serde_json::from_slice(bytes)?;
    if question.id != id {
        return Err(StoreError::Invalid(format!(
            "question id does not match {id}.json"
        )));
    }
    Ok(question)
}

/// `None` for a zero-length file: a reservation or a dropped question.
fn load(path: &Path) -> Option<Loaded> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) => {
            return Some(Err(LoadError {
                path: path.to_path_buf(),
                message: e.to_string(),
            }));
        }
    };
    if bytes.is_empty() {
        return None;
    }
    Some(
        decode(&bytes, path.file_stem()?.to_str()?).map_err(|e| LoadError {
            path: path.to_path_buf(),
            message: e.to_string(),
        }),
    )
}

fn format_id(n: u64) -> String {
    format!("q{n:04}")
}

/// `q0001.json` -> 1. Anything else in the directory is ignored.
fn parse_id(file_name: &str) -> Option<u64> {
    let stem = file_name.strip_suffix(".json")?;
    let digits = stem.strip_prefix('q')?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

fn is_valid_id(id: &str) -> bool {
    parse_id(&format!("{id}.json")).is_some()
}

pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Resolves symlinks; a path that cannot be resolved is used as written.
pub(crate) fn canonical(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ChoiceOption;

    fn new_question(label: &str) -> NewQuestion {
        NewQuestion {
            context: "ctx".into(),
            question: format!("Pick {label}?"),
            options: vec![ChoiceOption {
                label: label.into(),
                pros: vec!["p".into()],
                cons: vec!["c".into()],
            }],
        }
    }

    #[test]
    fn ids_are_sequential_and_skip_existing_files() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path());
        assert_eq!(store.create(new_question("a")).unwrap().id, "q0001");
        fs::write(store.dir().join("q0007.json"), b"garbage").unwrap();
        assert_eq!(store.create(new_question("b")).unwrap().id, "q0008");
    }

    #[test]
    fn create_rejects_invalid_and_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path());
        let mut bad = new_question("a");
        bad.options[0].cons.clear();
        match store.create(bad) {
            Err(StoreError::Invalid(m)) => {
                assert_eq!(m, "options[0].cons must have at least one item")
            }
            other => panic!("expected Invalid, got {other:?}"),
        }
        assert!(!store.dir().exists());
    }

    #[test]
    fn answer_round_trip_and_answered_once() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path());
        let q = store.create(new_question("a")).unwrap();
        let answered = store
            .answer(
                &q.id,
                Answer::Choice {
                    index: 0,
                    label: "a".into(),
                },
            )
            .unwrap();
        assert_eq!(answered.status, Status::Answered);
        assert!(answered.answered_at.is_some());
        let read_back = store.get(&q.id).unwrap();
        assert_eq!(read_back, answered);
        match store.answer(
            &q.id,
            Answer::FreeText {
                text: "again".into(),
            },
        ) {
            Err(StoreError::AlreadyAnswered(id)) => assert_eq!(id, q.id),
            other => panic!("expected AlreadyAnswered, got {other:?}"),
        }
        assert!(
            !store
                .dir()
                .join(format!("{}.json.tmp{}", q.id, std::process::id()))
                .exists()
        );
    }

    #[test]
    fn choice_index_out_of_range_is_invalid() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path());
        let q = store.create(new_question("a")).unwrap();
        assert!(matches!(
            store.answer(
                &q.id,
                Answer::Choice {
                    index: 3,
                    label: "x".into()
                }
            ),
            Err(StoreError::Invalid(_))
        ));
    }

    #[test]
    fn list_reports_malformed_files_and_skips_reservations() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path());
        assert!(store.list().unwrap().is_empty());
        let q = store.create(new_question("a")).unwrap();
        fs::write(store.dir().join("q0002.json"), b"{not json").unwrap();
        fs::write(store.dir().join("q0003.json"), b"").unwrap();
        fs::write(store.dir().join("notes.txt"), b"ignored").unwrap();
        let listed = store.list().unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].as_ref().unwrap().id, q.id);
        let err = listed[1].as_ref().unwrap_err();
        assert!(err.path.ends_with("q0002.json"));
        assert!(!err.message.is_empty());
    }

    #[test]
    fn a_mismatched_id_cannot_redirect_a_queue_operation() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path());
        let q = store.create(new_question("original")).unwrap();
        fs::copy(store.path_for(&q.id), store.path_for("q0002")).unwrap();
        assert!(store.list().unwrap()[1].is_err());
        assert!(store.drop_posed("q0002").is_err());
        assert!(
            store
                .answer(
                    "q0002",
                    Answer::FreeText {
                        text: "wrong".into()
                    }
                )
                .is_err()
        );
        assert_eq!(store.get(&q.id).unwrap(), q);
    }

    #[test]
    fn get_rejects_unknown_and_unsafe_ids() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path());
        assert!(matches!(store.get("q0042"), Err(StoreError::NotFound(_))));
        assert!(matches!(
            store.get("../etc/passwd"),
            Err(StoreError::NotFound(_))
        ));
    }

    #[test]
    fn discover_walks_up_to_nearest_queue_and_stops_before_home() {
        let tmp = tempfile::tempdir().unwrap();
        let home = canonical(tmp.path());
        let project = home.join("work/project");
        let nested = project.join("sub/deep");
        let sibling = home.join("work/other");
        fs::create_dir_all(&nested).unwrap();
        fs::create_dir_all(&sibling).unwrap();
        // ~/.quey/questions should not hijack unrelated projects below $HOME.
        fs::create_dir_all(home.join(".quey/questions")).unwrap();
        Store::open(&project).create(new_question("a")).unwrap();

        assert_eq!(
            Store::discover(&nested, Some(&home)).unwrap().root(),
            project
        );
        assert_eq!(
            Store::discover(&sibling, Some(&home)).unwrap().root(),
            sibling
        );
        assert_eq!(Store::discover(&home, Some(&home)).unwrap().root(), home);

        fs::create_dir(nested.join(".quey")).unwrap();
        fs::write(nested.join(".quey/questions"), b"broken queue").unwrap();
        assert!(Store::discover(&nested, Some(&home)).is_err());
    }

    #[test]
    fn two_writers_cannot_both_answer_or_drop_one_question() {
        let dir = tempfile::tempdir().unwrap();
        for round in 0..40 {
            let store = Store::open(dir.path());
            let id = store.create(new_question("a")).unwrap().id;
            let start = std::sync::Arc::new(std::sync::Barrier::new(2));
            let writers: Vec<_> = (0..2)
                .map(|writer| {
                    let (root, id, start) = (dir.path().to_path_buf(), id.clone(), start.clone());
                    std::thread::spawn(move || {
                        let store = Store::open(root);
                        start.wait();
                        if round % 2 == 1 && writer == 1 {
                            store.drop_posed(&id)
                        } else {
                            let text = format!("{writer}");
                            store.answer(&id, Answer::FreeText { text }).map(|_| ())
                        }
                    })
                })
                .collect();
            let done: Vec<_> = writers.into_iter().map(|w| w.join().unwrap()).collect();
            let saved = done.iter().filter(|r| r.is_ok()).count();
            assert_eq!(saved, 1, "round {round}: {done:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_lock_file_this_user_cannot_write_still_locks() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path());
        let id = store.create(new_question("a")).unwrap().id;
        let lock = store.dir().join(LOCK_FILE);
        File::create(&lock).unwrap();
        for mode in [0o444, 0o222] {
            fs::set_permissions(&lock, fs::Permissions::from_mode(mode)).unwrap();
            let id = store.create(new_question("b")).unwrap().id;
            store.drop_posed(&id).unwrap();
        }
        let text = "ok".to_string();
        store.answer(&id, Answer::FreeText { text }).unwrap();
    }

    #[test]
    fn dropping_does_not_truncate_a_linked_copy() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path());
        let q = store.create(new_question("keep")).unwrap();
        let copy = dir.path().join("backup.json");
        fs::hard_link(store.path_for(&q.id), &copy).unwrap();
        store.drop_posed(&q.id).unwrap();
        assert!(fs::metadata(copy).unwrap().len() > 0);
        assert_eq!(fs::metadata(store.path_for(&q.id)).unwrap().len(), 0);
    }

    #[test]
    fn drop_removes_posed_and_refuses_answered() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path());
        let q1 = store.create(new_question("a")).unwrap();
        let q2 = store.create(new_question("b")).unwrap();
        store
            .answer(
                &q2.id,
                Answer::Choice {
                    index: 0,
                    label: "b".into(),
                },
            )
            .unwrap();

        store.drop_posed(&q1.id).unwrap();
        assert!(matches!(store.get(&q1.id), Err(StoreError::NotFound(_))));
        assert!(matches!(
            store.drop_posed(&q2.id),
            Err(StoreError::AlreadyAnswered(_))
        ));
        assert!(matches!(
            store.drop_posed("q9999"),
            Err(StoreError::NotFound(_))
        ));
        // A dropped question is gone, but its id is never handed out again.
        store
            .drop_posed(&store.create(new_question("c")).unwrap().id)
            .unwrap();
        assert_eq!(store.create(new_question("d")).unwrap().id, "q0004");
        assert_eq!(store.list().unwrap().len(), 2);
    }
}
