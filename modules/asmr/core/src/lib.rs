//! ASMR Remote engine: talks to the authenticated PC task service and keeps
//! a small phone-side state for search, file selection and job progress.

use asmr_protocol::asmr::{self, Job, LocalAudio, State, Track, Work};
use asmr_protocol::asmr::Commands as _;
use bern::CommandError;
use bern::media::MediaSource;
use enji_protocol::enji;
use enji_kit::store;
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{json, Value};
use std::fs;
use std::io::{Read, Write};
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Deserialize)]
struct ApiWork {
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    circle: String,
    #[serde(default)]
    release: String,
    #[serde(default)]
    duration: String,
    #[serde(default)]
    rate: String,
    #[serde(default)]
    downloads: String,
    #[serde(default)]
    nsfw: bool,
    #[serde(default)]
    cover: String,
    #[serde(default)]
    vas: String,
    #[serde(default)]
    tags: String,
}

#[derive(Deserialize)]
struct SearchReply {
    #[serde(default)]
    works: Vec<ApiWork>,
}

#[derive(Deserialize)]
struct TrackReply {
    path: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    kind: String,
    #[serde(default = "default_true")]
    selectable: bool,
}

#[derive(Deserialize)]
struct FolderReply {
    path: String,
    #[serde(default)]
    depth: u64,
    #[serde(default)]
    total_count: u64,
    #[serde(default)]
    total_size: u64,
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
struct DetailReply {
    #[serde(default)]
    title: String,
    #[serde(default)]
    tracks: Vec<TrackReply>,
    #[serde(default)]
    folders: Vec<FolderReply>,
}

#[derive(Clone)]
struct CatalogNode {
    name: String,
    path: String,
    size: u64,
    kind: String,
    is_folder: bool,
    selectable: bool,
    selected: bool,
}

#[derive(Clone, Deserialize)]
struct ArtifactReply {
    name: String,
}

#[derive(Deserialize)]
struct BaiduDownloadReply {
    url: String,
    #[serde(default)]
    access_token: String,
    #[serde(default)]
    user_agent: String,
    #[serde(default)]
    size: u64,
}

#[derive(Deserialize)]
struct ApiErrorReply {
    #[serde(default)]
    error: String,
}

#[derive(Clone)]
struct BaiduCredential {
    token: String,
    expires_at: u64,
}

#[derive(Deserialize)]
struct BaiduFileMetaItem {
    #[serde(default)]
    dlink: String,
    #[serde(default)]
    size: u64,
}

#[derive(Deserialize)]
struct BaiduFileMetaReply {
    #[serde(default)]
    errno: i64,
    #[serde(default)]
    errmsg: String,
    #[serde(default)]
    list: Vec<BaiduFileMetaItem>,
}

#[derive(Clone, Deserialize)]
struct JobReply {
    id: String,
    #[serde(default)]
    work_ids: Vec<String>,
    #[serde(default)]
    status: String,
    #[serde(default)]
    progress: f64,
    #[serde(default)]
    message: String,
    #[serde(default)]
    artifact: Option<ArtifactReply>,
    #[serde(default)]
    baidu_status: String,
    #[serde(default)]
    baidu_progress: f64,
    #[serde(default)]
    baidu_path: String,
    #[serde(default)]
    baidu_url: String,
    #[serde(default)]
    baidu_fs_id: String,
    #[serde(default)]
    baidu_access_token: String,
    #[serde(default)]
    baidu_token_expires_at: u64,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Deserialize)]
struct JobsReply {
    #[serde(default)]
    jobs: Vec<JobReply>,
}

#[derive(Deserialize)]
struct HealthReply {
    ok: bool,
}

enum Answer {
    Connected(String, String),
    Search(Vec<Work>, String),
    Detail(String, String, Vec<CatalogNode>),
    Jobs(Vec<Job>, Vec<(String, BaiduCredential)>),
    Created,
    Progress(i64, String),
    Imported(usize, String),
    PollJobs,
    Failed(String),
}

pub struct AsmrEngine {
    state: State,
    inbox: Arc<Mutex<Vec<Answer>>>,
    server: String,
    token: String,
    started: bool,
    quiet: bool,
    catalog: Vec<CatalogNode>,
    expanded: HashSet<String>,
    detail_cache: HashMap<String, (String, Vec<CatalogNode>)>,
    poll_scheduled: bool,
    baidu_credentials: HashMap<String, BaiduCredential>,
}

impl Default for AsmrEngine {
    fn default() -> Self {
        let saved = store::read("asmr_session.json");
        let server = saved["server"].as_str().unwrap_or("").to_string();
        let token = saved["token"].as_str().unwrap_or("").to_string();
        let wallpaper = store::read("asmr_wallpaper.json")["url"]
            .as_str()
            .unwrap_or("")
            .to_string();
        Self {
            state: State {
                connected: false,
                busy: false,
                server: server.clone(),
                message: if server.is_empty() {
                    "请填写电脑地址和访问令牌".into()
                } else {
                    "正在连接电脑".into()
                },
                error: String::new(),
                searched: String::new(),
                detail_open: false,
                detail_work_id: String::new(),
                detail_title: String::new(),
                wallpaper: MediaSource::new(wallpaper.clone()),
                has_wallpaper: !wallpaper.is_empty(),
                selected_count: 0,
                selected_bytes: 0,
                works: Vec::new(),
                tracks: Vec::new(),
                jobs: Vec::new(),
                local: Vec::new(),
            },
            inbox: Arc::default(),
            server,
            token,
            started: false,
            quiet: true,
            catalog: Vec::new(),
            expanded: HashSet::new(),
            detail_cache: HashMap::new(),
            poll_scheduled: false,
            baidu_credentials: HashMap::new(),
        }
    }
}

fn parent_path(path: &str) -> Option<&str> {
    path.rsplit_once('/').map(|(parent, _)| parent).filter(|parent| !parent.is_empty())
}

fn base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn catalog_from_reply(reply: DetailReply) -> Vec<CatalogNode> {
    let mut catalog = reply
        .folders
        .into_iter()
        .map(|folder| CatalogNode {
            name: base_name(&folder.path).to_string(),
            path: folder.path,
            size: folder.total_size,
            kind: "folder".into(),
            is_folder: true,
            selectable: folder.total_count > 0,
            selected: false,
        })
        .collect::<Vec<_>>();
    catalog.extend(reply.tracks.into_iter().map(|track| CatalogNode {
        name: base_name(&track.path).to_string(),
        path: track.path,
        size: track.size,
        kind: track.kind,
        is_folder: false,
        selectable: track.selectable,
        selected: false,
    }));
    catalog
}

fn append_visible(
    catalog: &[CatalogNode],
    expanded: &HashSet<String>,
    parent: Option<&str>,
    depth: i64,
    visible: &mut Vec<Track>,
) {
    let mut children = catalog
        .iter()
        .enumerate()
        .filter(|(_, node)| {
            let owner = parent_path(&node.path).filter(|candidate| {
                catalog
                    .iter()
                    .any(|folder| folder.is_folder && folder.path == *candidate)
            });
            owner == parent
        })
        .collect::<Vec<_>>();
    children.sort_by(|(_, left), (_, right)| {
        right
            .is_folder
            .cmp(&left.is_folder)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });
    for (index, node) in children {
        let mut row = Track {
            id: index as i64,
            name: node.name.clone(),
            path: node.path.clone(),
            size: node.size.min(i64::MAX as u64) as i64,
            kind: node.kind.clone(),
            depth,
            indent: depth * 14,
            is_folder: node.is_folder,
            expanded: node.is_folder && expanded.contains(&node.path),
            selectable: node.selectable,
            selected: node.selected,
        };
        if node.is_folder {
            let prefix = format!("{}/", node.path);
            let descendants = catalog
                .iter()
                .filter(|item| !item.is_folder && item.selectable && item.path.starts_with(&prefix))
                .collect::<Vec<_>>();
            row.selectable = !descendants.is_empty();
            row.selected = !descendants.is_empty() && descendants.iter().all(|item| item.selected);
        }
        let recurse = row.is_folder && row.expanded;
        let child_parent = node.path.clone();
        visible.push(row);
        if recurse {
            append_visible(catalog, expanded, Some(&child_parent), depth + 1, visible);
        }
    }
}

fn visible_tracks(catalog: &[CatalogNode], expanded: &HashSet<String>) -> Vec<Track> {
    let mut visible = Vec::new();
    append_visible(catalog, expanded, None, 0, &mut visible);
    visible
}

impl AsmrEngine {
    fn spawn(&self, future: impl std::future::Future<Output = Answer> + Send + 'static) {
        let (inbox, waker) = (self.inbox.clone(), bern::wake::waker());
        enji_kit::runtime().spawn(async move {
            let answer = future.await;
            inbox.lock().unwrap_or_else(|e| e.into_inner()).push(answer);
            if let Some(waker) = waker {
                waker.wake();
            }
        });
    }

    fn request(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> reqwest::RequestBuilder {
        let base = self.server.trim_end_matches('/');
        let mut request = reqwest::Client::builder()
            .timeout(Duration::from_secs(120))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
            .request(method, format!("{base}{path}"))
            .bearer_auth(&self.token);
        if let Some(body) = body {
            request = request.json(&body);
        }
        request
    }

    fn works(raw: Vec<ApiWork>, server: &str) -> Vec<Work> {
        raw.into_iter()
            .enumerate()
            .map(|(index, item)| {
                let meta = [item.circle.clone(), item.vas, item.duration, item.release]
                    .into_iter()
                    .filter(|value| !value.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ");
                let cover = if item.cover.starts_with("http://") || item.cover.starts_with("https://") {
                    item.cover
                } else if item.cover.starts_with('/') {
                    format!("{}{}", server.trim_end_matches('/'), item.cover)
                } else {
                    String::new()
                };
                Work {
                    id: index as i64,
                    work_id: item.id,
                    title: item.title,
                    circle: item.circle,
                    meta,
                    cover: MediaSource::new(cover),
                    tags: item.tags,
                    nsfw: item.nsfw,
                }
            })
            .collect()
    }

    fn jobs(raw: Vec<JobReply>) -> Vec<Job> {
        raw.into_iter()
            .enumerate()
            .map(|(index, item)| Job {
                id: index as i64,
                job_id: item.id,
                title: item.work_ids.join(", "),
                status: item.status,
                progress: item.progress.round().clamp(0.0, 100.0) as i64,
                message: item.message,
                artifact: item.artifact.map(|a| a.name).unwrap_or_default(),
                baidu_status: item.baidu_status,
                baidu_progress: item.baidu_progress.round().clamp(0.0, 100.0) as i64,
                baidu_path: item.baidu_path,
                baidu_url: item.baidu_url,
                baidu_fs_id: item.baidu_fs_id,
                error: item.error.unwrap_or_default(),
            })
            .collect()
    }

    fn recalc_selection(&mut self) {
        self.state.selected_count = self
            .catalog
            .iter()
            .filter(|item| !item.is_folder && item.selectable && item.selected)
            .count() as i64;
        self.state.selected_bytes = self
            .catalog
            .iter()
            .filter(|item| !item.is_folder && item.selectable && item.selected)
            .map(|item| item.size.min(i64::MAX as u64) as i64)
            .sum();
        self.state.tracks = visible_tracks(&self.catalog, &self.expanded);
    }

    fn apply_detail(&mut self, work_id: String, title: String, catalog: Vec<CatalogNode>) {
        self.catalog = catalog;
        self.expanded.clear();
        self.recalc_selection();
        self.state.detail_work_id = work_id;
        self.state.detail_title = title;
        self.state.detail_open = true;
        self.state.busy = false;
        self.state.error.clear();
        self.state.message = if self.catalog.is_empty() {
            "这个作品没有可显示的文件".into()
        } else {
            "请选择要下载的文件夹或文件".into()
        };
    }

    fn sync_local(&mut self) -> bool {
        let Some(core) = enji::current_state() else {
            return false;
        };
        let mut local = Vec::new();
        for (index, song) in core.local.iter().enumerate() {
            let imported = song.file.contains("/Documents/ASMR/")
                || song.file.contains("ASMRImports");
            if !imported {
                continue;
            }
            local.push(LocalAudio {
                id: index as i64,
                name: song.name.clone(),
                artists: song.artists.clone(),
                duration: song.duration.clone(),
                file: song.file.clone(),
                cover: song.cover.clone(),
            });
        }
        let changed = local.len() != self.state.local.len()
            || local
                .iter()
                .zip(self.state.local.iter())
                .any(|(left, right)| left.file != right.file || left.name != right.name);
        self.state.local = local;
        changed
    }

    fn load_jobs(&self) {
        let server = self.server.clone();
        let token = self.token.clone();
        self.spawn(async move {
            let client = reqwest::Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new());
            let base = server.trim_end_matches('/');
            match client
                .get(format!("{base}/api/jobs"))
                .bearer_auth(&token)
                .send()
                .await
            {
                Ok(response) if response.status().is_success() => match response.json::<JobsReply>().await {
                    Ok(reply) => {
                        let credentials = reply
                            .jobs
                            .iter()
                            .filter(|job| {
                                !job.baidu_access_token.is_empty()
                                    && job.baidu_token_expires_at > unix_now() + 60
                            })
                            .map(|job| {
                                (
                                    job.id.clone(),
                                    BaiduCredential {
                                        token: job.baidu_access_token.clone(),
                                        expires_at: job.baidu_token_expires_at,
                                    },
                                )
                            })
                            .collect::<Vec<_>>();
                        Answer::Jobs(Self::jobs(reply.jobs), credentials)
                    }
                    Err(error) => Answer::Failed(error.to_string()),
                },
                Ok(response) => Answer::Failed(format!("任务列表请求失败：HTTP {}", response.status())),
                Err(error) => Answer::Failed(error.to_string()),
            }
        });
    }

    fn schedule_jobs_refresh(&mut self) {
        if self.poll_scheduled {
            return;
        }
        self.poll_scheduled = true;
        let inbox = self.inbox.clone();
        let waker = bern::wake::waker();
        enji_kit::runtime().spawn(async move {
            tokio::time::sleep(Duration::from_secs(2)).await;
            inbox
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(Answer::PollJobs);
            if let Some(waker) = waker {
                waker.wake();
            }
        });
    }
}

fn jobs_need_poll(jobs: &[Job]) -> bool {
    jobs.iter().any(|job| {
        !matches!(
            job.status.as_str(),
            "completed" | "completed_with_errors" | "failed" | "interrupted"
        ) || job.baidu_status == "uploading"
    })
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

async fn fetch_baidu_download_info(
    token: &str,
    fs_id: &str,
) -> Result<BaiduDownloadReply, String> {
    let mut url = reqwest::Url::parse("https://pan.baidu.com/rest/2.0/xpan/multimedia")
        .map_err(|e| e.to_string())?;
    url.query_pairs_mut()
        .append_pair("method", "filemetas")
        .append_pair("access_token", token)
        .append_pair("fsids", &format!("[{fs_id}]"))
        .append_pair("dlink", "1");
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let response = client
        .get(url)
        .header("User-Agent", "pan.baidu.com")
        .header("Referer", "https://pan.baidu.com/")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("百度网盘文件信息请求失败：HTTP {}", response.status()));
    }
    let reply = response
        .json::<BaiduFileMetaReply>()
        .await
        .map_err(|e| format!("百度网盘文件信息响应异常：{e}"))?;
    if reply.errno != 0 {
        return Err(format!(
            "百度网盘文件信息查询失败（{}）：{}",
            reply.errno, reply.errmsg
        ));
    }
    let item = reply
        .list
        .into_iter()
        .find(|item| !item.dlink.is_empty())
        .ok_or_else(|| "百度网盘没有返回下载地址".to_string())?;
    Ok(BaiduDownloadReply {
        url: item.dlink,
        access_token: token.to_string(),
        user_agent: "pan.baidu.com".into(),
        size: item.size,
    })
}

async fn resolve_baidu_via_pc(
    request: reqwest::RequestBuilder,
) -> Result<BaiduDownloadReply, String> {
    let response = request.send().await.map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        let detail = serde_json::from_str::<ApiErrorReply>(&text)
            .ok()
            .map(|reply| reply.error)
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| text.chars().take(200).collect());
        return Err(format!("HTTP {status} {detail}"));
    }
    response
        .json::<BaiduDownloadReply>()
        .await
        .map_err(|e| format!("百度网盘下载地址响应异常：{e}"))
}

impl asmr::Commands for AsmrEngine {
    fn connect(&mut self, server: String, token: String) -> Result<(), CommandError> {
        let server = server.trim().trim_end_matches('/').to_string();
        let token = token.trim().to_string();
        if server.is_empty() || token.is_empty() {
            return Err(CommandError::new("missing_connection", "请填写电脑地址和访问令牌"));
        }
        self.server = server.clone();
        self.token = token.clone();
        self.state.busy = true;
        self.state.error.clear();
        self.state.message = "正在连接电脑".into();
        let inbox = self.inbox.clone();
        let waker = bern::wake::waker();
        enji_kit::runtime().spawn(async move {
            let client = reqwest::Client::builder()
                .timeout(Duration::from_secs(15))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new());
            let answer = match client
                .get(format!("{}/api/health", server.trim_end_matches('/')))
                .bearer_auth(&token)
                .send()
                .await
            {
                Ok(response) if response.status().is_success() => match response.json::<HealthReply>().await {
                    Ok(health) if health.ok => Answer::Connected(server, token),
                    Ok(_) => Answer::Failed("电脑端返回异常".into()),
                    Err(error) => Answer::Failed(error.to_string()),
                },
                Ok(response) => Answer::Failed(format!("连接失败：HTTP {}", response.status())),
                Err(error) => Answer::Failed(error.to_string()),
            };
            inbox.lock().unwrap_or_else(|e| e.into_inner()).push(answer);
            if let Some(waker) = waker {
                waker.wake();
            }
        });
        Ok(())
    }

    fn search(&mut self, text: String) -> Result<(), CommandError> {
        let query = text.trim().to_string();
        if query.is_empty() {
            return Err(CommandError::new("empty_query", "请输入检索词或 RJ 号"));
        }
        if self.server.is_empty() || self.token.is_empty() {
            return Err(CommandError::new("missing_connection", "请先连接电脑"));
        }
        self.state.busy = true;
        self.state.error.clear();
        self.state.message = "正在检索".into();
        let request = self.request(reqwest::Method::POST, "/api/search", Some(json!({"query": query, "page_size": 20})));
        let server = self.server.clone();
        self.spawn(async move {
            match request.send().await {
                Ok(response) if response.status().is_success() => match response.json::<SearchReply>().await {
                    Ok(reply) => Answer::Search(Self::works(reply.works, &server), query),
                    Err(error) => Answer::Failed(error.to_string()),
                },
                Ok(response) => Answer::Failed(format!("检索失败：HTTP {}", response.status())),
                Err(error) => Answer::Failed(error.to_string()),
            }
        });
        Ok(())
    }

    fn refresh(&mut self) -> Result<(), CommandError> {
        if self.server.is_empty() || self.token.is_empty() {
            return Err(CommandError::new("missing_connection", "请先连接电脑"));
        }
        self.load_jobs();
        Ok(())
    }

    fn open_work(&mut self, work_id: String) -> Result<(), CommandError> {
        if work_id.is_empty() {
            return Err(CommandError::new("missing_work", "作品编号为空"));
        }
        if let Some((title, catalog)) = self.detail_cache.get(&work_id).cloned() {
            self.apply_detail(work_id, title, catalog);
            return Ok(());
        }
        self.state.busy = true;
        self.state.error.clear();
        self.catalog.clear();
        self.expanded.clear();
        self.state.tracks.clear();
        self.state.selected_count = 0;
        self.state.selected_bytes = 0;
        self.state.detail_open = true;
        self.state.detail_work_id = work_id.clone();
        self.state.detail_title = work_id.clone();
        self.state.message = "正在读取文件夹，请稍候".into();
        let request = self.request(reqwest::Method::POST, "/api/detail", Some(json!({"work_id": work_id.clone()})));
        self.spawn(async move {
            match request.send().await {
                Ok(response) if response.status().is_success() => match response.json::<DetailReply>().await {
                    Ok(reply) => Answer::Detail(work_id, reply.title.clone(), catalog_from_reply(reply)),
                    Err(error) => Answer::Failed(error.to_string()),
                },
                Ok(response) => Answer::Failed(format!("读取文件夹失败：HTTP {}", response.status())),
                Err(error) => Answer::Failed(error.to_string()),
            }
        });
        Ok(())
    }

    fn close_work(&mut self) -> Result<(), CommandError> {
        self.state.detail_open = false;
        self.state.busy = false;
        self.catalog.clear();
        self.expanded.clear();
        self.state.tracks.clear();
        self.recalc_selection();
        Ok(())
    }

    fn toggle_track(&mut self, path: String) -> Result<(), CommandError> {
        let Some(index) = self.catalog.iter().position(|item| item.path == path) else {
            return Ok(());
        };
        if self.catalog[index].is_folder {
            let prefix = format!("{path}/");
            let descendants = self
                .catalog
                .iter()
                .enumerate()
                .filter(|(_, item)| {
                    !item.is_folder && item.selectable && item.path.starts_with(&prefix)
                })
                .map(|(index, _)| index)
                .collect::<Vec<_>>();
            if descendants.is_empty() {
                return Ok(());
            }
            let selected = !descendants.iter().all(|index| self.catalog[*index].selected);
            for index in descendants {
                self.catalog[index].selected = selected;
            }
            self.recalc_selection();
        } else if self.catalog[index].selectable {
            self.catalog[index].selected = !self.catalog[index].selected;
            self.recalc_selection();
        }
        Ok(())
    }

    fn toggle_folder(&mut self, path: String) -> Result<(), CommandError> {
        let is_folder = self
            .catalog
            .iter()
            .any(|item| item.is_folder && item.path == path);
        if !is_folder {
            return Ok(());
        }
        if !self.expanded.remove(&path) {
            self.expanded.insert(path);
        }
        self.recalc_selection();
        Ok(())
    }

    fn select_all(&mut self, selected: bool) -> Result<(), CommandError> {
        for item in &mut self.catalog {
            if !item.is_folder && item.selectable {
                item.selected = selected;
            }
        }
        self.recalc_selection();
        Ok(())
    }

    fn create_job(&mut self, work_id: String, selected_only: bool) -> Result<(), CommandError> {
        let work_id = if work_id.is_empty() { self.state.detail_work_id.clone() } else { work_id };
        let files = if selected_only {
            self.catalog
                .iter()
                .filter(|item| !item.is_folder && item.selectable && item.selected)
                .map(|item| item.path.clone())
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        if selected_only && files.is_empty() {
            return Err(CommandError::new("empty_selection", "请至少选择一个音频文件"));
        }
        self.state.busy = true;
        self.state.error.clear();
        self.state.message = "正在创建任务".into();
        let mut body = json!({"work_ids": [work_id], "package": true});
        if !files.is_empty() {
            body["include_files"] = json!(files);
        }
        let request = self.request(reqwest::Method::POST, "/api/jobs", Some(body));
        self.spawn(async move {
            match request.send().await {
                Ok(response) if response.status().is_success() => Answer::Created,
                Ok(response) => Answer::Failed(format!("创建任务失败：HTTP {}", response.status())),
                Err(error) => Answer::Failed(error.to_string()),
            }
        });
        Ok(())
    }

    fn download_artifact(&mut self, job_id: String) -> Result<(), CommandError> {
        let job_id = job_id.trim().to_string();
        if job_id.is_empty() {
            return Err(CommandError::new("missing_job", "任务编号为空"));
        }
        if self.server.is_empty() || self.token.is_empty() {
            return Err(CommandError::new("missing_connection", "请先连接电脑"));
        }
        self.state.busy = true;
        self.state.error.clear();
        self.state.message = "正在获取百度网盘下载地址".into();
        let fs_id = self
            .state
            .jobs
            .iter()
            .find(|job| job.job_id == job_id)
            .map(|job| job.baidu_fs_id.clone())
            .unwrap_or_default();
        let credential = self
            .baidu_credentials
            .get(&job_id)
            .filter(|credential| credential.expires_at > unix_now() + 60)
            .cloned();
        let pc_resolve_request = self.request(
            reqwest::Method::GET,
            &format!("/api/baidu/download/{job_id}"),
            None,
        );
        let inbox = self.inbox.clone();
        let waker = bern::wake::waker();
        enji_kit::runtime().spawn(async move {
            let answer = async {
                let info = if let Some(credential) = credential.as_ref() {
                    if fs_id.is_empty() {
                        resolve_baidu_via_pc(pc_resolve_request)
                            .await
                            .map_err(|error| format!("获取百度网盘下载地址失败：{error}"))?
                    } else {
                        match fetch_baidu_download_info(&credential.token, &fs_id).await {
                            Ok(info) => info,
                            Err(direct_error) => resolve_baidu_via_pc(pc_resolve_request)
                                .await
                                .map_err(|fallback| {
                                    format!(
                                        "百度网盘直连失败：{direct_error}；电脑回退也失败：{fallback}"
                                    )
                                })?,
                        }
                    }
                } else {
                    resolve_baidu_via_pc(pc_resolve_request)
                        .await
                        .map_err(|error| format!("获取百度网盘下载地址失败：{error}"))?
                };
                let mut url =
                    reqwest::Url::parse(&info.url).map_err(|e| format!("百度网盘地址无效：{e}"))?;
                if !info.access_token.is_empty()
                    && !url.query_pairs().any(|(key, _)| key == "access_token")
                {
                    url.query_pairs_mut()
                        .append_pair("access_token", &info.access_token);
                }
                let root = asmr_import_root();
                let downloads = root.join(".downloads");
                fs::create_dir_all(&downloads).map_err(|e| e.to_string())?;
                let part = downloads.join(format!("{job_id}.zip.part"));
                let zip_path = downloads.join(format!("{job_id}.zip"));
                let mut existing = fs::metadata(&part).map(|value| value.len()).unwrap_or(0);
                let user_agent = if info.user_agent.is_empty() {
                    "pan.baidu.com"
                } else {
                    &info.user_agent
                };
                let client = reqwest::Client::builder()
                    .connect_timeout(Duration::from_secs(30))
                    .build()
                    .map_err(|e| e.to_string())?;
                let new_request = || {
                    client
                        .get(url.clone())
                        .header("User-Agent", user_agent)
                        .header("Referer", "https://pan.baidu.com/")
                };
                let mut request = new_request();
                if existing > 0 {
                    request = request.header("Range", format!("bytes={existing}-"));
                }
                let mut response = request.send().await.map_err(|e| e.to_string())?;
                if existing > 0 && response.status() == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
                    let _ = fs::remove_file(&part);
                    existing = 0;
                    response = new_request().send().await.map_err(|e| e.to_string())?;
                }
                let status = response.status();
                if !status.is_success() {
                    return Err(format!("百度网盘下载失败：HTTP {status}"));
                }
                let content_type = response
                    .headers()
                    .get("content-type")
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if content_type.contains("application/json")
                    || content_type.contains("text/html")
                {
                    let text = response.text().await.unwrap_or_default();
                    return Err(format!(
                        "百度网盘拒绝下载：{}",
                        text.chars().take(200).collect::<String>()
                    ));
                }
                let remaining = response.content_length().unwrap_or(0);
                let resumed = existing > 0 && status == reqwest::StatusCode::PARTIAL_CONTENT;
                let mut done = if resumed { existing } else { 0 };
                let total = if resumed {
                    info.size.max(done + remaining)
                } else if info.size > 0 {
                    info.size
                } else {
                    remaining
                };
                let mut file = if resumed {
                    fs::OpenOptions::new()
                        .append(true)
                        .open(&part)
                        .map_err(|e| e.to_string())?
                } else {
                    fs::File::create(&part).map_err(|e| e.to_string())?
                };
                let mut stream = response.bytes_stream();
                let mut last_report = done;
                while let Some(chunk) = stream.next().await {
                    let chunk = chunk.map_err(|e| e.to_string())?;
                    file.write_all(&chunk).map_err(|e| e.to_string())?;
                    done += chunk.len() as u64;
                    if done - last_report >= 512 * 1024 || (total > 0 && done >= total) {
                        last_report = done;
                        let percent = if total > 0 {
                            ((done as f64 / total as f64) * 100.0).round() as i64
                        } else {
                            0
                        };
                        inbox
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(Answer::Progress(percent, "正在从百度网盘下载".into()));
                        if let Some(waker) = waker.clone() {
                            waker.wake();
                        }
                    }
                }
                drop(file);
                if total > 0 && done < total {
                    return Err(format!(
                        "百度网盘下载未完成（{done}/{total} 字节）"
                    ));
                }
                if zip_path.exists() {
                    let _ = fs::remove_file(&zip_path);
                }
                fs::rename(&part, &zip_path).map_err(|e| e.to_string())?;

                inbox
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(Answer::Progress(100, "正在解压并导入音乐库".into()));
                if let Some(waker) = waker.clone() {
                    waker.wake();
                }

                let staging = root.join(format!(".import-{job_id}"));
                let final_dir = root.join(&job_id);
                if staging.exists() {
                    let _ = fs::remove_dir_all(&staging);
                }
                fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
                extract_zip(&zip_path, &staging)?;
                let lyric_count = write_bilingual_lyrics(&staging);
                if final_dir.exists() {
                    fs::remove_dir_all(&final_dir).map_err(|e| e.to_string())?;
                }
                fs::rename(&staging, &final_dir).map_err(|e| e.to_string())?;
                let _ = fs::remove_file(&zip_path);
                let _ = fs::remove_dir_all(&downloads);
                let audio_count = count_audio_files(&final_dir);
                enji::calls::rescan();
                Ok::<(usize, String), String>((
                    audio_count,
                    format!(
                        "已导入 {audio_count} 个音频、{lyric_count} 份双语歌词到本地音乐库"
                    ),
                ))
            }
            .await;
            let answer = match answer {
                Ok((count, message)) => Answer::Imported(count, message),
                Err(error) => Answer::Failed(error),
            };
            inbox.lock().unwrap_or_else(|e| e.into_inner()).push(answer);
            if let Some(waker) = waker {
                waker.wake();
            }
        });
        Ok(())
    }

    fn set_wallpaper(&mut self, file: MediaSource) -> Result<(), CommandError> {
        let file = file.url.trim().to_string();
        if file.is_empty() {
            return Err(CommandError::new("missing_wallpaper", "没有选择图片"));
        }
        store::write("asmr_wallpaper.json", &json!({"url": file}));
        self.state.wallpaper = MediaSource::new(file);
        self.state.has_wallpaper = true;
        self.state.message = "自定义壁纸已更新".into();
        Ok(())
    }

    fn clear_wallpaper(&mut self) -> Result<(), CommandError> {
        store::write("asmr_wallpaper.json", &json!({"url": ""}));
        self.state.wallpaper = MediaSource::new("");
        self.state.has_wallpaper = false;
        self.state.message = "已恢复默认背景".into();
        Ok(())
    }

    fn play_local(&mut self, file: String) -> Result<(), CommandError> {
        let Some(core) = enji::current_state() else {
            return Err(CommandError::new("local_unavailable", "本地音乐库尚未就绪"));
        };
        let Some((index, _)) = core
            .local
            .iter()
            .enumerate()
            .find(|(_, song)| song.file == file)
        else {
            return Err(CommandError::new("track_missing", "找不到这个本地音轨"));
        };
        let _ = enji::calls::play(enji::Source::Local, index as i64);
        Ok(())
    }

    fn open_url(&mut self, url: String) -> Result<(), CommandError> {
        if !url.starts_with("https://pan.baidu.com/") {
            return Err(CommandError::new("invalid_url", "只允许打开百度网盘地址"));
        }
        bern::platform::open_https(&url)
            .map_err(|error| CommandError::new("open_failed", error.message))
    }
}

impl asmr::Engine for AsmrEngine {
    fn state(&self) -> &State {
        &self.state
    }

    fn wake(&mut self) {
        let first = !self.started;
        self.started = true;
        if first && !self.server.is_empty() && !self.token.is_empty() {
            let server = self.server.clone();
            let token = self.token.clone();
            let _ = self.connect(server, token);
        }
        let arrived: Vec<Answer> = self
            .inbox
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect();
        self.quiet = !first && arrived.is_empty();
        for answer in arrived {
            match answer {
                Answer::Connected(server, token) => {
                    self.state.busy = false;
                    self.server = server.clone();
                    self.token = token.clone();
                    self.state.server = server.clone();
                    self.state.connected = true;
                    self.state.error.clear();
                    self.state.message = "电脑已连接".into();
                    store::write("asmr_session.json", &json!({"server": server, "token": token}));
                    self.load_jobs();
                }
                Answer::Search(works, query) => {
                    self.state.busy = false;
                    self.state.works = works;
                    self.state.searched = query;
                    self.state.message = format!("找到 {} 个作品", self.state.works.len());
                    self.load_jobs();
                }
                Answer::Detail(work_id, title, catalog) => {
                    if self.detail_cache.len() >= 12 {
                        self.detail_cache.clear();
                    }
                    self.detail_cache
                        .insert(work_id.clone(), (title.clone(), catalog.clone()));
                    if self.state.detail_open && self.state.detail_work_id == work_id {
                        self.apply_detail(work_id, title, catalog);
                    }
                }
                Answer::Jobs(jobs, credentials) => {
                    for (job_id, credential) in credentials {
                        self.baidu_credentials.insert(job_id, credential);
                    }
                    let active = jobs_need_poll(&jobs);
                    self.state.jobs = jobs;
                    if active {
                        self.schedule_jobs_refresh();
                    }
                }
                Answer::Created => {
                    self.state.busy = false;
                    self.state.message = "任务已提交".into();
                    self.load_jobs();
                }
                Answer::Progress(percent, message) => {
                    self.state.busy = true;
                    self.state.message = format!("{message} {percent}%");
                }
                Answer::Imported(_count, message) => {
                    self.state.busy = false;
                    self.state.message = message;
                    self.state.error.clear();
                    self.load_jobs();
                }
                Answer::PollJobs => {
                    self.poll_scheduled = false;
                    self.load_jobs();
                }
                Answer::Failed(error) => {
                    self.state.busy = false;
                    self.state.error = error.clone();
                    self.state.message = String::new();
                }
            }
        }
        if self.sync_local() {
            self.quiet = false;
        }
    }

    fn quiet(&self) -> bool {
        self.quiet
    }
}

fn asmr_import_root() -> PathBuf {
    #[cfg(target_os = "ios")]
    {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(enji_kit::store::dir)
            .join("Documents")
            .join("ASMR")
    }
    #[cfg(not(target_os = "ios"))]
    {
        enji_kit::store::dir().join("ASMRImports")
    }
}

fn extract_zip(zip_path: &Path, destination: &Path) -> Result<(), String> {
    let file = fs::File::open(zip_path).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|e| e.to_string())?;
        let Some(relative) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
            continue;
        };
        if relative.components().any(|part| {
            matches!(
                part,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        }) {
            continue;
        }
        if entry.is_dir() {
            fs::create_dir_all(destination.join(relative)).map_err(|e| e.to_string())?;
            continue;
        }
        if !allowed_import_file(&relative) {
            continue;
        }
        let output = destination.join(relative);
        if let Some(parent) = output.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        fs::write(output, bytes).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn allowed_import_file(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|value| value.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "flac"
            | "mp3"
            | "m4a"
            | "wav"
            | "aac"
            | "ogg"
            | "opus"
            | "wma"
            | "srt"
            | "ass"
            | "lrc"
            | "jpg"
            | "jpeg"
            | "png"
            | "webp"
            | "json"
            | "txt"
    )
}

fn is_audio(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|value| value.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "flac" | "mp3" | "m4a" | "wav" | "aac" | "ogg" | "opus" | "wma"
    )
}

fn collect_files(root: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, files);
        } else if path.is_file() {
            files.push(path);
        }
    }
}

fn count_audio_files(root: &Path) -> usize {
    let mut files = Vec::new();
    collect_files(root, &mut files);
    files.into_iter().filter(|path| is_audio(path)).count()
}

fn write_bilingual_lyrics(root: &Path) -> usize {
    let mut files = Vec::new();
    collect_files(root, &mut files);
    let mut written = 0;
    for audio in files.iter().filter(|path| is_audio(path)) {
        let Some(parent) = audio.parent() else {
            continue;
        };
        let Some(stem) = audio.file_stem().and_then(|value| value.to_str()) else {
            continue;
        };
        let zh_path = parent.join(format!("{stem}.chs.srt"));
        let ja_path = parent.join(format!("{stem}.jpn.srt"));
        let plain_path = parent.join(format!("{stem}.srt"));
        let zh_text = fs::read_to_string(&zh_path)
            .ok()
            .or_else(|| fs::read_to_string(&plain_path).ok());
        let ja_text = fs::read_to_string(&ja_path).ok();
        if zh_text.is_none() && ja_text.is_none() {
            continue;
        }
        let zh = zh_text
            .as_deref()
            .map(parse_srt)
            .unwrap_or_default();
        let ja = ja_text
            .as_deref()
            .map(parse_srt)
            .unwrap_or_default();
        let lrc = build_bilingual_lrc(&zh, &ja);
        if lrc.is_empty() {
            continue;
        }
        let lrc_path = parent.join(format!("{stem}.lrc"));
        if fs::write(&lrc_path, lrc).is_ok() {
            written += 1;
        }
    }
    written
}

fn parse_srt(text: &str) -> Vec<(i64, String)> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut cues = Vec::new();
    for block in normalized.split("\n\n") {
        let lines: Vec<&str> = block.lines().collect();
        let Some(time_index) = lines.iter().position(|line| line.contains("-->")) else {
            continue;
        };
        let Some((left, _)) = lines[time_index].split_once("-->") else {
            continue;
        };
        let Some(start) = parse_srt_time(left.trim()) else {
            continue;
        };
        let text = lines
            .iter()
            .skip(time_index + 1)
            .map(|line| strip_srt_markup(line.trim()))
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if !text.is_empty() {
            cues.push((start, text));
        }
    }
    cues.sort_by_key(|(time, _)| *time);
    cues
}

fn parse_srt_time(value: &str) -> Option<i64> {
    let normalized = value.replace(',', ".");
    let parts: Vec<&str> = normalized.split(':').collect();
    if parts.len() != 3 {
        return None;
    }
    let hours: f64 = parts[0].parse().ok()?;
    let minutes: f64 = parts[1].parse().ok()?;
    let seconds: f64 = parts[2].parse().ok()?;
    Some(((hours * 3600.0 + minutes * 60.0 + seconds) * 1000.0).round() as i64)
}

fn strip_srt_markup(value: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for ch in value.chars() {
        match ch {
            '<' => inside = true,
            '>' => inside = false,
            _ if !inside => out.push(ch),
            _ => {}
        }
    }
    out.replace('{', "").replace('}', "")
}

fn lrc_stamp(millis: i64) -> String {
    let centis = (millis.max(0) + 5) / 10;
    format!("[{:02}:{:02}.{:02}]", centis / 6000, centis / 100 % 60, centis % 100)
}

fn build_bilingual_lrc(zh: &[(i64, String)], ja: &[(i64, String)]) -> String {
    let mut out = String::new();
    if zh.is_empty() {
        for (time, text) in ja {
            out.push_str(&format!("{}{}\n", lrc_stamp(*time), text));
        }
        return out;
    }
    for (index, (time, chinese)) in zh.iter().enumerate() {
        let japanese = ja
            .get(index)
            .filter(|(other, _)| (*other - *time).abs() <= 150)
            .or_else(|| {
                ja.iter()
                    .min_by_key(|(other, _)| (*other - *time).abs())
                    .filter(|(other, _)| (*other - *time).abs() <= 150)
            })
            .map(|(_, text)| text.as_str());
        if let Some(japanese) = japanese {
            out.push_str(&format!("{}{}\n", lrc_stamp(*time), japanese));
        }
        out.push_str(&format!("{}{}\n", lrc_stamp(*time), chinese));
    }
    out
}
