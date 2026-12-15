//! Protocol of ASMR Remote: the PC connection, asmr.one search results,
//! selectable audio files and persistent translation jobs.

#[bern::protocol(namespace = "asmr", version = 1)]
pub mod asmr {
    use bern::prelude::*;

    #[value]
    pub struct Work {
        pub id: i64,
        #[content]
        pub work_id: String,
        #[content]
        pub title: String,
        #[content]
        pub circle: String,
        #[content]
        pub meta: String,
        pub cover: MediaSource,
        #[content]
        pub tags: String,
        pub nsfw: bool,
    }

    #[value]
    pub struct Track {
        pub id: i64,
        #[content]
        pub name: String,
        #[content]
        pub path: String,
        pub size: i64,
        #[content]
        pub kind: String,
        pub depth: i64,
        pub indent: i64,
        pub is_folder: bool,
        pub expanded: bool,
        pub selectable: bool,
        pub selected: bool,
    }

    #[value]
    pub struct Job {
        pub id: i64,
        #[content]
        pub job_id: String,
        #[content]
        pub title: String,
        #[content]
        pub status: String,
        pub progress: i64,
        #[content]
        pub message: String,
        #[content]
        pub artifact: String,
        #[content]
        pub baidu_status: String,
        pub baidu_progress: i64,
        #[content]
        pub baidu_path: String,
        #[content]
        pub baidu_url: String,
        #[content]
        pub baidu_fs_id: String,
        #[content]
        pub error: String,
    }

    #[value]
    pub struct LocalAudio {
        pub id: i64,
        #[content]
        pub name: String,
        #[content]
        pub artists: String,
        #[content]
        pub duration: String,
        #[content]
        pub file: String,
        pub cover: MediaSource,
    }

    #[value]
    pub struct LocalAlbum {
        pub id: i64,
        #[content]
        pub name: String,
        #[content]
        pub artists: String,
        pub cover: MediaSource,
        pub track_count: i64,
    }

    #[state]
    pub struct State {
        pub connected: bool,
        pub busy: bool,
        #[content]
        pub server: String,
        #[content]
        pub message: String,
        #[content]
        pub error: String,
        #[content]
        pub searched: String,
        pub detail_open: bool,
        #[content]
        pub detail_work_id: String,
        #[content]
        pub detail_title: String,
        pub wallpaper: MediaSource,
        pub has_wallpaper: bool,
        pub selected_count: i64,
        pub selected_bytes: i64,
        /// A download waiting for the user to choose its network policy.
        #[content]
        pub download_prompt_job_id: String,
        /// The single phone-side download/import operation, also restored
        /// after the iOS app was suspended or replaced by the system.
        pub download_active: bool,
        #[content]
        pub download_phase: String,
        pub download_progress: i64,
        #[content]
        pub download_message: String,
        #[content]
        pub download_job_id: String,
        #[keyed(id)]
        pub works: Vec<Work>,
        #[keyed(id)]
        pub tracks: Vec<Track>,
        #[keyed(id)]
        pub jobs: Vec<Job>,
        #[keyed(id)]
        pub local: Vec<LocalAudio>,
        #[keyed(id)]
        pub local_albums: Vec<LocalAlbum>,
    }

    #[commands]
    pub trait Commands {
        /// Test and save the connection to the PC task service.
        fn connect(&mut self, server: String, token: String) -> Result<(), CommandError>;
        /// Search asmr.one through the PC service.
        fn search(&mut self, text: String) -> Result<(), CommandError>;
        /// Reload persistent jobs from the PC.
        fn refresh(&mut self) -> Result<(), CommandError>;
        /// Load the folders and audio files of a work.
        fn open_work(&mut self, work_id: String) -> Result<(), CommandError>;
        /// Close the audio-file picker.
        fn close_work(&mut self) -> Result<(), CommandError>;
        /// Toggle one audio file.
        fn toggle_track(&mut self, path: String) -> Result<(), CommandError>;
        /// Expand or collapse a folder in the work tree.
        fn toggle_folder(&mut self, path: String) -> Result<(), CommandError>;
        /// Select or clear every audio file in the open work.
        fn select_all(&mut self, selected: bool) -> Result<(), CommandError>;
        /// Start download, translation and packaging on the PC.
        fn create_job(&mut self, work_id: String, selected_only: bool) -> Result<(), CommandError>;
        /// Ask to download a finished ZIP. iOS asks for a network policy
        /// first; other platforms start immediately.
        fn request_download(&mut self, job_id: String) -> Result<(), CommandError>;
        /// Download the finished ZIP with the chosen network policy, import
        /// its audio into Enji's local library and generate bilingual LRC.
        fn download_artifact(
            &mut self,
            job_id: String,
            allow_cellular: bool,
        ) -> Result<(), CommandError>;
        /// Dismiss the network choice without starting a download.
        fn cancel_download_choice(&mut self) -> Result<(), CommandError>;
        /// Retry only the local import of an already downloaded, valid ZIP.
        fn retry_download_import(&mut self) -> Result<(), CommandError>;
        /// Store a phone-picked image as the ASMR page wallpaper.
        fn set_wallpaper(&mut self, file: MediaSource) -> Result<(), CommandError>;
        /// Remove the custom ASMR wallpaper.
        fn clear_wallpaper(&mut self) -> Result<(), CommandError>;
        /// Play an imported ASMR audio through Enji's local player.
        fn play_local(&mut self, file: String) -> Result<(), CommandError>;
        /// Play every imported track of one sound-work album.
        fn play_album(&mut self, id: i64) -> Result<(), CommandError>;
        /// Open a Baidu Netdisk URL in the system browser/app.
        fn open_url(&mut self, url: String) -> Result<(), CommandError>;
    }
}
