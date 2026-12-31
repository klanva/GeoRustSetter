use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::model::PhotoFormat;

#[derive(Debug, Error)]
pub enum GrsError {
    #[error("I/O error on {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("Unsupported file format: {0}")]
    UnsupportedFormat(String),
    #[error("Malformed image or metadata header in {path}: {reason}")]
    MalformedMetadata { path: String, reason: String },
    #[error("Invalid GPS coordinates: lat={lat}, lon={lon}")]
    InvalidCoordinates { lat: f64, lon: f64 },
    #[error("ExifTool error: {0}")]
    ExifTool(String),
    #[error("Internal error: {0}")]
    Other(String),
}

pub type GrsResult<T> = Result<T, GrsError>;

/// High-level error classification for user-facing error dialogs and diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WriteErrorKind {
    FileLocked,
    ReadOnly,
    UnsupportedVideoContainer,
    ExifToolMissing,
    ExifToolFailed,
    MalformedFile,
    DiskFull,
    Io,
}

/// Structured per-file write failure ready for UI error modals and logs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileWriteFailure {
    pub path: PathBuf,
    pub file_name: String,
    pub format: PhotoFormat,
    pub kind: WriteErrorKind,
    pub summary_ru: String,
    pub summary_en: String,
    pub technical_detail: String,
}

/// Classify a raw write error message into a structured, human-readable [`FileWriteFailure`].
pub fn classify_write_error(
    path: &Path,
    format: PhotoFormat,
    err_msg: &str,
) -> FileWriteFailure {
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let lc = err_msg.to_ascii_lowercase();

    let (kind, summary_ru, summary_en) = if lc.contains("os error 32")
        || lc.contains("sharing violation")
        || lc.contains("being used by another process")
        || lc.contains("процесс не может получить доступ")
    {
        (
            WriteErrorKind::FileLocked,
            "Файл занят другой программой (плеер, Проводник или облачный диск). Закройте его и повторите сохранение.".to_string(),
            "File is locked by another program (player, Explorer, or cloud sync). Close it and retry saving.".to_string(),
        )
    } else if lc.contains("os error 5")
        || lc.contains("permission denied")
        || lc.contains("access is denied")
        || lc.contains("read-only")
        || lc.contains("отказано в доступе")
    {
        (
            WriteErrorKind::ReadOnly,
            "Нет прав на запись или установлен атрибут «Только чтение». Проверьте свойства файла и права доступа к папке.".to_string(),
            "Permission denied or file is read-only. Check file attributes and folder write permissions.".to_string(),
        )
    } else if lc.contains("os error 112")
        || lc.contains("os error 28")
        || lc.contains("not enough space")
        || lc.contains("no space left")
        || lc.contains("disk full")
    {
        (
            WriteErrorKind::DiskFull,
            "Недостаточно свободного места на диске для безопасной записи метаданных.".to_string(),
            "Not enough free disk space to safely write metadata.".to_string(),
        )
    } else if (lc.contains("exiftool") && lc.contains("not found"))
        || lc.contains("without an exiftoolpool")
        || lc.contains("exiftool is required")
        || lc.contains("exiftool unavailable")
    {
        (
            WriteErrorKind::ExifToolMissing,
            "Для записи в этот формат требуется ExifTool. Установите его в один клик в «Настройки → Зависимости».".to_string(),
            "ExifTool is required to write this format. Install it in one click under Settings → Dependencies.".to_string(),
        )
    } else if lc.contains("fragmented mp4")
        || lc.contains("moof")
        || lc.contains("mfra")
        || lc.contains("cmov")
        || lc.contains("size32 == 0")
        || lc.contains("exceeds 4 gb")
        || lc.contains("unsupported mp4")
        || lc.contains("missing required 'moov'")
    {
        (
            WriteErrorKind::UnsupportedVideoContainer,
            "Нестандартная или фрагментированная структура видеофайла MP4/MOV. Установите ExifTool для резервной записи или проверьте, не повреждён ли файл.".to_string(),
            "Non-standard or fragmented MP4/MOV container layout. Install ExifTool for fallback writing or verify the video file is intact.".to_string(),
        )
    } else if lc.contains("exiftool")
        || lc.contains("0 image files updated")
        || lc.contains("timed out")
    {
        (
            WriteErrorKind::ExifToolFailed,
            "ExifTool не смог обновить файл. Разверните технические подробности или откройте лог.".to_string(),
            "ExifTool failed to update the file. Expand technical details or open the log for stderr output.".to_string(),
        )
    } else if lc.contains("malformed")
        || lc.contains("corrupt")
        || lc.contains("missing jpeg soi")
        || lc.contains("invalid png")
        || lc.contains("truncated")
        || lc.contains("exceeds 64kb")
    {
        (
            WriteErrorKind::MalformedFile,
            "Заголовок файла повреждён или не соответствует формату. Запись отменена для защиты данных.".to_string(),
            "File header is corrupted or malformed. Write was aborted to protect your data.".to_string(),
        )
    } else {
        (
            WriteErrorKind::Io,
            "Ошибка ввода-вывода при записи метаданных. Разверните подробности или откройте лог.".to_string(),
            "I/O error while writing metadata. Expand technical details or open the log.".to_string(),
        )
    };

    FileWriteFailure {
        path: path.to_path_buf(),
        file_name,
        format,
        kind,
        summary_ru,
        summary_en,
        technical_detail: err_msg.to_string(),
    }
}
