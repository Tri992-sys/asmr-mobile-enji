//! ASMR Remote mobile page: connect to the PC, search asmr.one, choose
//! audio files and monitor the persistent PC translation queue.

use asmr_protocol::asmr;
use bern::prelude::*;

#[bern::session]
pub struct AsmrDraft {
    pub server: String,
    pub token: String,
    pub query: String,
    pub wallpaper_file: MediaSource,
    pub finished: bool,
}

#[component]
pub fn asmr_albums_page(asmr: asmr::Client) -> impl View {
    ui! {
        ScrollView(restore_key: "asmr:albums") {
            Column(gap: 16, padding_x: if window.compact { 16 } else { 32 }, padding_y: 18) {
                if asmr.local_album_open {
                    IconButton(id: asmr_album_back, icon: "chevron.left", height: 40, font_size: 20, variant: round, label: tr! { "zh-Hans" => "返回音声专辑", "en" => "Back to Albums" }) => asmr.close_local_album()
                    Row(gap: 18, align: center) {
                        if asmr.local_album_has_cover {
                            Image(source: asmr.local_album_cover, width: 180, height: 180, aspect: 1, fit: cover, corner: 14, label: asmr.local_album_title)
                        } else {
                            Stack(width: 180, height: 180) {
                                Label(title: tr! { "zh-Hans" => "暂无封面", "en" => "No Cover" }, icon: "music.note", display: icon, font_size: 42)
                            }
                        }
                        Column(gap: 7) {
                            Text(content: asmr.local_album_title, style: title2, bold: true, lines: 3)
                            Text(content: asmr.local_album_artists, style: headline, emphasis: secondary, lines: 2)
                            Text(content: tr! { "zh-Hans" => "{count} 首 · 音声作品", "en" => "{count} tracks · Voice work"; count: asmr.local_album_track_count }, style: caption, emphasis: secondary)
                            Button(id: asmr_album_play_all, label: tr! { "zh-Hans" => "播放", "en" => "Play" }, icon: "play.fill", prominence: prominent, shape: capsule, height: 38) => asmr.play_album(asmr.local_album_id)
                        }
                    }
                    Column(gap: 2) {
                        ForEach(items: asmr.local_album_tracks, key: index) |track| {
                            Button(id: asmr_album_track, label: track.name, variant: row, width: fill) {
                                Row(gap: 10, padding_y: 8, align: center) {
                                    Text(content: tr! { "zh-Hans" => "{number}", "en" => "{number}"; number: track.id }, style: caption, emphasis: secondary)
                                    Text(content: track.name, style: callout, lines: 2)
                                }
                            } => asmr.play_album_track(asmr.local_album_id, track.index)
                        }
                    }
                } else {
                    Text(content: tr! { "zh-Hans" => "音声专辑", "en" => "Voice Albums" }, style: large_title)
                    Flow(gap: 16) {
                        ForEach(items: asmr.local_albums, key: id) |album| {
                            Column(gap: 6, width: if window.compact { 166 } else { 204 }) {
                                Button(id: asmr_album_card, label: album.name, variant: card) {
                                    if album.has_cover {
                                        Image(source: album.cover, aspect: 1, fit: cover, corner: 12)
                                    } else {
                                        Stack(width: 166, height: 166) {
                                            Label(title: tr! { "zh-Hans" => "暂无封面", "en" => "No Cover" }, icon: "music.note", display: icon, font_size: 40)
                                        }
                                    }
                                } => asmr.open_local_album(album.id)
                                Text(content: album.name, style: headline, bold: true, lines: 2)
                                Text(content: tr! { "zh-Hans" => "{artist} · {count} 首", "en" => "{artist} · {count} songs"; artist: album.artists, count: album.track_count }, style: caption, emphasis: secondary, lines: 1)
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
pub fn asmr_page(asmr: asmr::Client, #[session] draft: AsmrDraft) -> impl View {
    ui! {
        Stack {
            if asmr.has_wallpaper {
                Stack(under_bars: true) {
                    Image(source: asmr.wallpaper, fit: cover)
                    Canvas(label: asmr.detail_title) {
                        Shape(kind: rect, fill: surface.canvas, opacity: 0.52)
                    }
                }
            }
            ScrollView(restore_key: "asmr:home") {
                Column(gap: 18, padding_x: if window.compact { 16 } else { 32 }, padding_y: 18) {
                Text(content: tr! { "zh-Hans" => "音声下载", "en" => "Voice Downloads" }, style: large_title)
                Row(gap: 8) {
                    Button(id: asmr_downloading_tab, label: tr! { "zh-Hans" => "下载中", "en" => "In Progress" }, icon: "arrow.down.circle", shape: capsule) => draft.finished.set(false)
                    Button(id: asmr_finished_tab, label: tr! { "zh-Hans" => "已完成", "en" => "Completed" }, icon: "checkmark.circle", shape: capsule) => draft.finished.set(true)
                }
                if draft.finished {
                    Column(gap: 10, padding_y: 8) {
                        ForEach(items: asmr.jobs, key: id) |job| {
                            if job.status == "completed" && job.baidu_status == "uploaded" {
                                Column(gap: 6, padding_x: 12, padding_y: 10) {
                                    Text(content: job.title, style: headline, bold: true, lines: 1)
                                    Text(content: tr! { "zh-Hans" => "已处理完成，可下载到手机", "en" => "Ready to download to this phone" }, style: caption, emphasis: secondary)
                                    Button(id: asmr_download_completed_artifact, label: tr! { "zh-Hans" => "下载并保存到音声专辑", "en" => "Download and Save to Albums" }, icon: "arrow.down.circle", prominence: prominent, width: fill, enabled: !asmr.busy) => asmr.download_artifact(job.job_id)
                                }
                            }
                        }
                    }
                }
                Row(gap: 8) {
                    Button(id: asmr_pick_wallpaper, label: tr! { "zh-Hans" => "选择自定义壁纸", "en" => "Choose Wallpaper" }, icon: "photo", pick: draft.wallpaper_file, files: ".png .jpg .jpeg .webp") => asmr.set_wallpaper(draft.wallpaper_file)
                    if asmr.has_wallpaper {
                        Button(id: asmr_clear_wallpaper, label: tr! { "zh-Hans" => "恢复默认背景", "en" => "Clear Wallpaper" }, icon: "arrow.uturn.backward", prominence: plain) => asmr.clear_wallpaper()
                    }
                }

                if !draft.finished && !asmr.connected {
                    Column(gap: 10, padding_y: 8) {
                        Text(content: tr! { "zh-Hans" => "连接电脑", "en" => "Connect to PC" }, style: title3, bold: true)
                        TextInput(id: asmr_server, label: tr! { "zh-Hans" => "电脑地址", "en" => "PC address" }, label_hidden: true, value: draft.server, prompt: tr! { "zh-Hans" => "http://电脑Tailscale地址:17653", "en" => "http://tailscale-ip:17653" })
                        TextInput(id: asmr_token, label: tr! { "zh-Hans" => "访问令牌", "en" => "Token" }, label_hidden: true, value: draft.token, prompt: tr! { "zh-Hans" => "访问令牌", "en" => "Access token" })
                        Button(id: asmr_connect, label: tr! { "zh-Hans" => "测试并保存", "en" => "Connect and Save" }, icon: "network", prominence: prominent, width: fill) => asmr.connect(draft.server, draft.token)
                    }
                } else if !draft.finished && asmr.connected {
                    Column(gap: 10) {
                        Text(content: tr! { "zh-Hans" => "已连接：{server}", "en" => "Connected: {server}"; server: asmr.server }, style: caption, emphasis: secondary)
                        Search(id: asmr_search, value: draft.query, prompt: tr! { "zh-Hans" => "标题、标签、声优或 RJ 号", "en" => "Title, tag, voice actor or RJ" }) => asmr.search(draft.query)
                        Row(gap: 10) {
                            Button(id: asmr_refresh, label: tr! { "zh-Hans" => "刷新任务", "en" => "Refresh Jobs" }, icon: "arrow.clockwise", prominence: prominent, width: fill, enabled: !asmr.busy) => asmr.refresh()
                            Button(id: asmr_reconnect, label: tr! { "zh-Hans" => "重新连接", "en" => "Reconnect" }, icon: "link", prominence: plain, enabled: !asmr.busy) => asmr.connect(draft.server, draft.token)
                        }
                    }
                }

                if asmr.message != "" {
                    Text(content: asmr.message, style: callout, emphasis: secondary)
                }
                if asmr.error != "" {
                    Text(content: asmr.error, style: callout, emphasis: secondary)
                }

                if !draft.finished && asmr.detail_open {
                    Column(gap: 12) {
                        Row(gap: 10, align: center) {
                            IconButton(id: asmr_detail_back, icon: "chevron.left", prominence: plain, label: tr! { "zh-Hans" => "返回", "en" => "Back" }) => asmr.close_work()
                            Column(gap: 2) {
                                Text(content: asmr.detail_work_id, style: caption, emphasis: secondary)
                                Text(content: asmr.detail_title, style: headline, bold: true)
                            }
                            Spacer
                        }
                        Row(gap: 8) {
                            Button(id: asmr_select_all, label: tr! { "zh-Hans" => "全选", "en" => "Select All" }, prominence: plain) => asmr.select_all(true)
                            Button(id: asmr_select_none, label: tr! { "zh-Hans" => "清空", "en" => "Clear" }, prominence: plain) => asmr.select_all(false)
                            Spacer
                            Text(content: tr! { "zh-Hans" => "已选 {count} 个文件", "en" => "{count} files selected"; count: asmr.selected_count }, style: caption, emphasis: secondary)
                        }
                        ForEach(items: asmr.tracks, key: id) |track| {
                            Row(gap: 6, padding_x: track.indent, align: center) {
                                if track.is_folder {
                                    if track.expanded {
                                        IconButton(id: asmr_folder_collapse, icon: "chevron.down", height: 34, font_size: 15, prominence: plain, label: tr! { "zh-Hans" => "折叠文件夹", "en" => "Collapse Folder" }) => asmr.toggle_folder(track.path)
                                    } else {
                                        IconButton(id: asmr_folder_expand, icon: "chevron.right", height: 34, font_size: 15, prominence: plain, label: tr! { "zh-Hans" => "展开文件夹", "en" => "Expand Folder" }) => asmr.toggle_folder(track.path)
                                    }
                                } else {
                                    Label(title: tr! { "zh-Hans" => "文件", "en" => "File" }, icon: "doc", display: icon, font_size: 14)
                                }
                                Column(gap: 2) {
                                    Button(id: asmr_track, label: track.name, variant: row, width: fill, enabled: track.selectable) => asmr.toggle_track(track.path)
                                    Row(gap: 8, padding_x: 10) {
                                        Text(content: track.kind, style: caption, emphasis: secondary)
                                        if track.selected {
                                            Text(content: tr! { "zh-Hans" => "已选择", "en" => "Selected" }, style: caption, emphasis: secondary)
                                        }
                                    }
                                }
                                Spacer
                                if track.selectable {
                                    if track.selected {
                                        IconButton(id: asmr_track_check_on, icon: "checkmark.circle.fill", height: 36, font_size: 18, prominence: plain, label: tr! { "zh-Hans" => "已选择", "en" => "Selected" }) => asmr.toggle_track(track.path)
                                    } else {
                                        IconButton(id: asmr_track_check_off, icon: "circle", height: 36, font_size: 18, prominence: plain, label: tr! { "zh-Hans" => "未选择", "en" => "Not Selected" }) => asmr.toggle_track(track.path)
                                    }
                                }
                            }
                        }
                        Button(id: asmr_create_selected, label: tr! { "zh-Hans" => "下载并翻译所选文件", "en" => "Download and Translate Selected" }, icon: "arrow.down.to.line", prominence: prominent, width: fill, enabled: !asmr.busy && asmr.selected_count > 0) => asmr.create_job(asmr.detail_work_id, true)
                    }
                } else if !draft.finished && asmr.connected {
                    Column(gap: 10) {
                        Text(content: tr! { "zh-Hans" => "搜索结果", "en" => "Search Results" }, style: title3, bold: true)
                        ForEach(items: asmr.works, key: id) |work| {
                            Column(gap: 5, padding_x: 12, padding_y: 10) {
                                Row(gap: 8, align: center) {
                                    Text(content: work.work_id, style: caption, emphasis: secondary)
                                    if work.nsfw {
                                        Text(content: tr! { "zh-Hans" => "18+", "en" => "18+" }, style: caption, emphasis: secondary)
                                    }
                                    Spacer
                                }
                                Image(source: work.cover, width: 96, height: 70, fit: cover, corner: 8, label: work.title)
                                Text(content: work.title, style: headline, bold: true, lines: 2)
                                if work.meta != "" {
                                    Text(content: work.meta, style: caption, emphasis: secondary, lines: 2)
                                }
                                if work.tags != "" {
                                    Text(content: work.tags, style: caption, emphasis: secondary, lines: 2)
                                }
                                Row(gap: 8, padding_y: 4) {
                                    Button(id: asmr_choose_files, label: tr! { "zh-Hans" => "选择文件", "en" => "Choose Files" }, icon: "folder", prominence: plain, enabled: !asmr.busy) => asmr.open_work(work.work_id)
                                    Spacer
                                    Button(id: asmr_download_all, label: tr! { "zh-Hans" => "全部下载并翻译", "en" => "Download All" }, icon: "arrow.down.to.line", prominence: prominent, enabled: !asmr.busy) => asmr.create_job(work.work_id, false)
                                }
                            }
                        }
                    }

                    Column(gap: 10, padding_y: 8) {
                        Text(content: tr! { "zh-Hans" => "任务", "en" => "Jobs" }, style: title3, bold: true)
                        ForEach(items: asmr.jobs, key: id) |job| {
                            if !(job.status == "completed" && job.baidu_status == "uploaded") {
                            Column(gap: 5, padding_x: 12, padding_y: 10) {
                                Row(gap: 8, align: center) {
                                    Text(content: job.title, style: headline, bold: true, lines: 1)
                                    Spacer
                                    Text(content: job.status, style: caption, emphasis: secondary)
                                }
                                Text(content: tr! { "zh-Hans" => "进度 {progress}%", "en" => "Progress {progress}%"; progress: job.progress }, style: caption, emphasis: secondary)
                                if job.message != "" {
                                    Text(content: job.message, style: caption, emphasis: secondary, lines: 2)
                                }
                                if job.artifact != "" {
                                    Text(content: tr! { "zh-Hans" => "成品：{name}", "en" => "Artifact: {name}"; name: job.artifact }, style: caption, emphasis: secondary)
                                }
                                if job.baidu_status != "" {
                                    Text(content: tr! { "zh-Hans" => "百度网盘：{status} {percent}%", "en" => "Baidu Netdisk: {status} {percent}%"; status: job.baidu_status, percent: job.baidu_progress }, style: caption, emphasis: secondary)
                                }
                                if job.baidu_path != "" {
                                    Text(content: tr! { "zh-Hans" => "网盘路径：{path}", "en" => "Netdisk path: {path}"; path: job.baidu_path }, style: caption, emphasis: secondary, lines: 2)
                                }
                                if job.baidu_url != "" {
                                    Button(id: asmr_open_baidu, label: tr! { "zh-Hans" => "在百度网盘打开", "en" => "Open in Baidu Netdisk" }, icon: "arrow.up.right.square", prominence: prominent, width: fill) => asmr.open_url(job.baidu_url)
                                }
                                if job.baidu_status == "uploaded" {
                                    Button(id: asmr_download_artifact, label: tr! { "zh-Hans" => "从百度网盘下载并导入音乐库", "en" => "Download from Baidu Netdisk and Import" }, icon: "arrow.down.circle", prominence: prominent, width: fill, enabled: !asmr.busy) => asmr.download_artifact(job.job_id)
                                }
                                if job.error != "" {
                                    Text(content: job.error, style: caption, emphasis: secondary, lines: 2)
                                }
                            }
                            }
                        }
                    }

                }
            }
        }
        }
    }
}
