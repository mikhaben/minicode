mod job;
mod matching;
mod scan;

use std::collections::HashMap;
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use self::job::{JobState, cancelled, state};
use self::matching::{GrepParser, glob_tokens};
use super::error::FilesError;
use super::files::FilesService;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::lock;
use minicode_platform::fs::paths::{expand_home, text};
use minicode_platform::process::command::CommandError;
use minicode_platform::process::git::GitRunner;
use minicode_protocol::search::{
    SearchMatch, SearchOptions, SearchParams, SearchRef, SearchState, SearchStatus, SearchTopic,
};
use minicode_runtime::{
    CallContext, TopicHandler, TopicItem, TopicStep, TopicStream, topic_params, watch_stream,
};

pub(crate) const MAX_MATCHES: usize = 500;
pub(crate) const MAX_SEARCH_FILE_BYTES: u64 = 512 * 1024;
pub(crate) const MAX_GREP_BYTES: usize = 4 * 1024 * 1024;

pub(crate) const SCAN_AFTER_PROGRESS: &str = "search.scan.after_progress";

pub type Progress = Arc<dyn Fn(&SearchResult) + Send + Sync>;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchResult {
    pub matches: Vec<SearchMatch>,
    pub truncated: bool,
}

#[derive(Clone)]
pub struct SearchService {
    inner: Arc<Inner>,
}

struct Inner {
    git: GitRunner,
    files: FilesService,
    table: Mutex<Table>,
}

#[derive(Default)]
struct Table {
    closing: bool,
    next_generation: u64,
    ids: HashMap<String, Slot>,
    live: HashMap<u64, Live>,
}

struct Slot {
    job: JobState,
    published: watch::Sender<TopicItem>,
}

impl Slot {
    fn new() -> Slot {
        let job = JobState::pending();
        let (published, _) = watch::channel(job.item());
        Slot { job, published }
    }

    fn publish(&self) {
        self.published.send_replace(self.job.item());
    }

    fn retained(&self) -> bool {
        self.job.retained(self.published.receiver_count())
    }
}

struct Live {
    cancel: CancellationToken,
    done: watch::Receiver<()>,
}

impl SearchService {
    pub fn new(git: GitRunner, files: FilesService) -> SearchService {
        SearchService {
            inner: Arc::new(Inner {
                git,
                files,
                table: Mutex::new(Table::default()),
            }),
        }
    }

    fn table(&self) -> MutexGuard<'_, Table> {
        lock(&self.inner.table)
    }

    pub async fn run(
        &self,
        params: SearchParams,
        cancel: &CancellationToken,
    ) -> Result<SearchState, BackendError> {
        let job = self.begin(&params.search_id, cancel)?;
        let progress: Progress = {
            let (service, search_id, generation) =
                (self.clone(), params.search_id.clone(), job.generation);
            Arc::new(move |result: &SearchResult| {
                service.progress(&search_id, generation, result);
            })
        };
        let outcome = self
            .search(
                &params.root,
                &params.query,
                &params.options,
                &job.cancel,
                progress,
            )
            .await;
        let last = match outcome {
            _ if job.cancel.is_cancelled() => cancelled(),
            Ok(result) => state(SearchStatus::Done, result),
            Err(FilesError::Command(CommandError::Cancelled)) => cancelled(),
            Err(error) => SearchState {
                error: Some(error.to_string()),
                ..state(SearchStatus::Error, SearchResult::default())
            },
        };
        job.finish(last.clone());
        Ok(last)
    }

    fn begin(&self, search_id: &str, cancel: &CancellationToken) -> Result<Job, BackendError> {
        let mut guard = self.table();
        let table = &mut *guard;
        if table.closing {
            return Err(stopping());
        }
        table.next_generation += 1;
        let generation = table.next_generation;
        let slot = table
            .ids
            .entry(search_id.to_owned())
            .or_insert_with(Slot::new);
        let replaced = slot.job.start(generation);
        slot.publish();
        if let Some(replaced) = replaced.and_then(|replaced| table.live.get(&replaced)) {
            replaced.cancel.cancel();
        }
        let token = cancel.child_token();
        let (done, finished) = watch::channel(());
        table.live.insert(
            generation,
            Live {
                cancel: token.clone(),
                done: finished,
            },
        );
        Ok(Job {
            service: self.clone(),
            search_id: search_id.to_owned(),
            generation,
            cancel: token,
            last: None,
            _done: done,
        })
    }

    fn progress(&self, search_id: &str, generation: u64, result: &SearchResult) {
        let mut table = self.table();
        if let Some(slot) = table.ids.get_mut(search_id)
            && slot.job.progress(generation, result.clone())
        {
            slot.publish();
        }
    }

    pub fn open(&self, search_id: &str) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        let mut table = self.table();
        if table.closing {
            return Err(stopping());
        }
        let slot = table
            .ids
            .entry(search_id.to_owned())
            .or_insert_with(Slot::new);
        let mut published = slot.published.subscribe();
        let first = published.borrow_and_update().clone();
        let stream = SearchStream {
            latest: watch_stream(published),
            _release: Release {
                service: self.clone(),
                search_id: search_id.to_owned(),
            },
        };
        Ok((first, Box::new(stream)))
    }

    pub async fn stop(&self) {
        let waits: Vec<watch::Receiver<()>> = {
            let mut table = self.table();
            table.closing = true;
            table
                .live
                .values()
                .map(|live| {
                    live.cancel.cancel();
                    live.done.clone()
                })
                .collect()
        };
        for mut done in waits {
            let _ = done.changed().await;
        }
        self.table().ids.clear();
    }

    pub async fn search(
        &self,
        root: &str,
        query: &str,
        options: &SearchOptions,
        cancel: &CancellationToken,
        progress: Progress,
    ) -> Result<SearchResult, FilesError> {
        if cancel.is_cancelled() {
            return Err(CommandError::Cancelled.into());
        }
        let query = query.trim();
        if query.is_empty() {
            return Ok(SearchResult::default());
        }
        self.inner.files.check_paths(&[root])?;
        let root = expand_home(root, self.inner.files.home());
        let meta = tokio::fs::metadata(&root)
            .await
            .map_err(|source| FilesError::io("search", &root, source))?;
        if !meta.is_dir() {
            return Err(FilesError::refused(
                "not_a_directory",
                format!("{}: Not a directory", root.display()),
            ));
        }
        let grep = self
            .grep(
                &root,
                query,
                options,
                cancel,
                MAX_GREP_BYTES,
                Arc::clone(&progress),
            )
            .await?;
        match grep {
            Some(result) => Ok(result),
            None => self.scan(&root, query, options, cancel, progress).await,
        }
    }

    pub async fn grep(
        &self,
        root: &Path,
        query: &str,
        options: &SearchOptions,
        cancel: &CancellationToken,
        max_bytes: usize,
        progress: Progress,
    ) -> Result<Option<SearchResult>, FilesError> {
        if cancel.is_cancelled() {
            return Err(CommandError::Cancelled.into());
        }
        let parser = Arc::new(Mutex::new(GrepParser::new(root, query, options)));
        let mut run = self.inner.git.options();
        run.max_bytes = max_bytes;
        run.cancel = cancel.clone();
        run.on_chunk = Some(Box::new({
            let parser = Arc::clone(&parser);
            move |chunk: &[u8]| {
                let mut parser = lock(&parser);
                if parser.push(chunk) {
                    progress(parser.result());
                }
                if parser.result().truncated {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            }
        }));
        let args = grep_args(query, options);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let output = self.inner.git.output(root, &args, run).await;
        if cancel.is_cancelled() {
            return Err(CommandError::Cancelled.into());
        }
        let output = match output {
            Ok(output) => output,
            Err(CommandError::Missing(_)) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if !output.truncated && !matches!(output.code, Some(0 | 1)) {
            if output
                .stderr
                .trim_start()
                .starts_with("fatal: not a git repository")
            {
                return Ok(None);
            }
            return Err(FilesError::Failed(if output.stderr.trim().is_empty() {
                format!("git grep failed with exit {:?}", output.code)
            } else {
                output.stderr.trim().to_owned()
            }));
        }
        let mut result = lock(&parser).take();
        result.truncated |= output.truncated;
        Ok(Some(result))
    }

    pub async fn scan(
        &self,
        root: &Path,
        query: &str,
        options: &SearchOptions,
        cancel: &CancellationToken,
        progress: Progress,
    ) -> Result<SearchResult, FilesError> {
        if cancel.is_cancelled() {
            return Err(CommandError::Cancelled.into());
        }
        if options.regex {
            return Err(FilesError::refused(
                "search_backend_unavailable",
                "Regex search requires an available Git repository search backend",
            ));
        }
        let (listed, truncated) = self
            .inner
            .files
            .list_project_files(&text(root), cancel, false)
            .await?;
        let (root, query, options, cancel) = (
            root.to_owned(),
            query.to_owned(),
            options.clone(),
            cancel.clone(),
        );
        tokio::task::spawn_blocking(move || {
            scan::scan_files(
                &root, &listed, &query, &options, truncated, &cancel, &*progress,
            )
        })
        .await
        .map_err(|error| FilesError::Failed(format!("the search scan failed: {error}")))?
    }
}

pub(crate) fn grep_args(query: &str, options: &SearchOptions) -> Vec<String> {
    let mut args: Vec<String> = [
        "grep",
        "-z",
        "-n",
        "-I",
        "--no-color",
        "--no-column",
        "--untracked",
    ]
    .map(String::from)
    .into();
    if !options.case_sensitive {
        args.push("-i".to_owned());
    }
    if options.whole_word {
        args.push("-w".to_owned());
    }
    args.push(if options.regex { "-E" } else { "-F" }.to_owned());
    args.extend(["-e".to_owned(), query.to_owned(), "--".to_owned()]);
    args.extend(glob_tokens(options.include.as_deref()).map(str::to_owned));
    args.extend(glob_tokens(options.exclude.as_deref()).map(|glob| format!(":(exclude){glob}")));
    args
}

fn stopping() -> BackendError {
    BackendError::new(ErrorCode::Unavailable, "search is stopping")
        .with_reason("stopping")
        .retryable()
}

struct Job {
    service: SearchService,
    search_id: String,
    generation: u64,
    cancel: CancellationToken,
    last: Option<SearchState>,
    _done: watch::Sender<()>,
}

impl Job {
    fn finish(mut self, last: SearchState) {
        self.last = Some(last);
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.cancel();
        let last = self.last.take().unwrap_or_else(cancelled);
        let mut guard = self.service.table();
        let table = &mut *guard;
        table.live.remove(&self.generation);
        if let Some(slot) = table.ids.get_mut(&self.search_id) {
            if slot.job.finish(self.generation, last) {
                slot.publish();
            }
            if !slot.retained() {
                table.ids.remove(&self.search_id);
            }
        }
    }
}

struct SearchStream {
    latest: Box<dyn TopicStream>,
    _release: Release,
}

#[async_trait]
impl TopicStream for SearchStream {
    async fn next(&mut self) -> Option<TopicStep> {
        self.latest.next().await
    }
}

struct Release {
    service: SearchService,
    search_id: String,
}

impl Drop for Release {
    fn drop(&mut self) {
        let mut table = self.service.table();
        if table
            .ids
            .get(&self.search_id)
            .is_some_and(|slot| !slot.retained())
        {
            table.ids.remove(&self.search_id);
        }
    }
}

pub(crate) struct SearchHandler {
    pub search: SearchService,
}

#[async_trait]
impl TopicHandler for SearchHandler {
    async fn open(
        &self,
        _ctx: CallContext,
        params: Value,
        _cursor: Option<String>,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        let SearchRef { search_id } = topic_params::<SearchTopic>(params)?;
        self.search.open(&search_id)
    }
}

#[cfg(test)]
mod tests;
