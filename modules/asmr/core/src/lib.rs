//! ASMR Remote engine: talks to the authenticated PC task service and keeps
//! a small phone-side state for search, file selection and job progress.

use asmr_protocol::asmr::{self, Job, State, Track, Work};
use bern::CommandError;
use enji_kit::store;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;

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
}

#[derive(Deserialize)]
struct DetailReply {
    #[serde(default)]
    title: String,
    #[serde(default)]
    tracks: Vec<TrackReply>,
}

#[derive(Clone, Deserialize)]
struct ArtifactReply {
    name: String,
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
    Detail(String, String, Vec<Track>),
    Jobs(Vec<Job>),
    Created,
    Failed(String),
}

pub struct AsmrEngine {
    state: State,
    inbox: Arc<Mutex<Vec<Answer>>>,
    server: String,
    token: String,
    started: bool,
    quiet: bool,
}

impl Default for AsmrEngine {
    fn default() -> Self {
        let saved = store::read("asmr_session.json");
        let server = saved["server"].as_str().unwrap_or("").to_string();
        let token = saved["token"].as_str().unwrap_or("").to_string();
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
                selected_count: 0,
                selected_bytes: 0,
                works: Vec::new(),
                tracks: Vec::new(),
                jobs: Vec::new(),
            },
            inbox: Arc::default(),
            server,
            token,
            started: false,
            quiet: true,
        }
    }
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

    fn works(raw: Vec<ApiWork>) -> Vec<Work> {
        raw.into_iter()
            .enumerate()
            .map(|(index, item)| {
                let meta = [item.circle, item.vas, item.duration, item.release]
                    .into_iter()
                    .filter(|value| !value.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ");
                Work {
                    id: index as i64,
                    work_id: item.id,
                    title: item.title,
                    circle: item.circle,
                    meta,
                    cover: item.cover,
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
                error: item.error.unwrap_or_default(),
            })
            .collect()
    }

    fn recalc_selection(&mut self) {
        self.state.selected_count = self.state.tracks.iter().filter(|t| t.selected).count() as i64;
        self.state.selected_bytes = self
            .state
            .tracks
            .iter()
            .filter(|t| t.selected)
            .map(|t| t.size)
            .sum();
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
                    Ok(reply) => Answer::Jobs(Self::jobs(reply.jobs)),
                    Err(error) => Answer::Failed(error.to_string()),
                },
                Ok(response) => Answer::Failed(format!("任务列表请求失败：HTTP {}", response.status())),
                Err(error) => Answer::Failed(error.to_string()),
            }
        });
    }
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
        self.spawn(async move {
            match request.send().await {
                Ok(response) if response.status().is_success() => match response.json::<SearchReply>().await {
                    Ok(reply) => Answer::Search(Self::works(reply.works), query),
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
        self.state.busy = true;
        self.state.detail_open = false;
        self.state.detail_work_id = work_id.clone();
        self.state.message = "正在读取文件夹".into();
        let request = self.request(reqwest::Method::POST, "/api/detail", Some(json!({"work_id": work_id.clone()})));
        self.spawn(async move {
            match request.send().await {
                Ok(response) if response.status().is_success() => match response.json::<DetailReply>().await {
                    Ok(reply) => {
                        let tracks = reply.tracks.into_iter().enumerate().map(|(index, track)| Track {
                            id: index as i64,
                            path: track.path,
                            size: track.size.min(i64::MAX as u64) as i64,
                            kind: track.kind,
                            selected: false,
                        }).collect();
                        Answer::Detail(work_id, reply.title, tracks)
                    }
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
        self.state.tracks.clear();
        self.recalc_selection();
        Ok(())
    }

    fn toggle_track(&mut self, path: String) -> Result<(), CommandError> {
        if let Some(track) = self.state.tracks.iter_mut().find(|track| track.path == path) {
            track.selected = !track.selected;
            self.recalc_selection();
        }
        Ok(())
    }

    fn select_all(&mut self, selected: bool) -> Result<(), CommandError> {
        for track in &mut self.state.tracks {
            track.selected = selected;
        }
        self.recalc_selection();
        Ok(())
    }

    fn create_job(&mut self, work_id: String, selected_only: bool) -> Result<(), CommandError> {
        let work_id = if work_id.is_empty() { self.state.detail_work_id.clone() } else { work_id };
        let files = if selected_only {
            self.state.tracks.iter().filter(|t| t.selected).map(|t| t.path.clone()).collect::<Vec<_>>()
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
            self.state.busy = false;
            match answer {
                Answer::Connected(server, token) => {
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
                    self.state.works = works;
                    self.state.searched = query;
                    self.state.message = format!("找到 {} 个作品", self.state.works.len());
                    self.load_jobs();
                }
                Answer::Detail(work_id, title, tracks) => {
                    self.state.detail_work_id = work_id;
                    self.state.detail_title = title;
                    self.state.tracks = tracks;
                    self.state.detail_open = true;
                    self.recalc_selection();
                    self.state.message = "请选择要下载的文件夹或文件".into();
                }
                Answer::Jobs(jobs) => {
                    self.state.jobs = jobs;
                }
                Answer::Created => {
                    self.state.message = "任务已提交".into();
                    self.load_jobs();
                }
                Answer::Failed(error) => {
                    self.state.error = error.clone();
                    self.state.message = String::new();
                }
            }
        }
    }

    fn quiet(&self) -> bool {
        self.quiet
    }
}
