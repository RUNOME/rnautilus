//! Lets other programs ask for files through the desktop portal.

use std::{
    env,
    ffi::OsString,
    io::{self, Read, Write},
    os::unix::ffi::OsStringExt,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{Mutex, PoisonError},
    thread,
};

use futures::channel::oneshot;
use serde::{Deserialize, Serialize};
use tracing::{error, info};
use zbus::{ObjectServer, OwnedObjectPath, Type, as_variant::optional, connection, fdo};

use crate::{
    CHOOSER_OPTION,
    chooser::{Choice, ChooserAnswer, ChooserRequest, FileFilter, Purpose},
};

const NAME: &str = "org.freedesktop.impl.portal.desktop.rnautilus";
const PATH: &str = "/org/freedesktop/portal/desktop";

/// How a request ended, in the numbers of the portal.
const CHOSEN: u32 = 0;
const CANCELLED: u32 = 1;
const FAILED: u32 = 2;

/// A question with its name, text, values and first answer.
type ChoiceParts = (String, String, Vec<(String, String)>, String);

/// What a program can say about the files it wants, where paths end with a zero.
#[derive(Debug, Default, Deserialize, Type)]
#[serde(default)]
#[zbus(signature = "a{sv}")]
struct Options {
    #[serde(with = "optional")]
    accept_label: Option<String>,
    #[serde(with = "optional")]
    multiple: Option<bool>,
    #[serde(with = "optional")]
    directory: Option<bool>,
    #[serde(with = "optional")]
    filters: Option<Vec<FileFilter>>,
    #[serde(with = "optional")]
    current_filter: Option<FileFilter>,
    #[serde(with = "optional")]
    choices: Option<Vec<ChoiceParts>>,
    #[serde(with = "optional")]
    current_name: Option<String>,
    #[serde(with = "optional")]
    current_folder: Option<Vec<u8>>,
    #[serde(with = "optional")]
    current_file: Option<Vec<u8>>,
    #[serde(with = "optional")]
    files: Option<Vec<Vec<u8>>>,
}

#[derive(Debug, Default, Serialize, Type)]
#[zbus(signature = "a{sv}")]
struct Results {
    #[serde(with = "optional", skip_serializing_if = "Option::is_none")]
    uris: Option<Vec<String>>,
    #[serde(with = "optional", skip_serializing_if = "Option::is_none")]
    choices: Option<Vec<(String, String)>>,
    #[serde(with = "optional", skip_serializing_if = "Option::is_none")]
    current_filter: Option<FileFilter>,
    /// Whether the program may also change files that it opens.
    #[serde(with = "optional", skip_serializing_if = "Option::is_none")]
    writable: Option<bool>,
}

fn path_from(mut bytes: Vec<u8>) -> PathBuf {
    let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len());
    bytes.truncate(end);
    PathBuf::from(OsString::from_vec(bytes))
}

/// Returns only the last part, so no name leads out of the chosen folder.
fn name_from(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// Removes the marks for keys, where two of them stand for a real one.
fn without_mnemonics(label: &str) -> String {
    let parts: Vec<String> = label.split("__").map(|part| part.replace('_', "")).collect();
    parts.join("_")
}

impl Options {
    fn request(self, title: &str, purpose: Purpose) -> ChooserRequest {
        let usual = match purpose {
            Purpose::OpenFiles => ("Open File", "Open"),
            Purpose::OpenFolders => ("Open Folder", "Select"),
            Purpose::SaveFile => ("Save File", "Save"),
            Purpose::SaveFiles(_) => ("Save Files", "Save"),
        };
        let or_usual = |text: String, usual: &str| if text.is_empty() { usual.to_owned() } else { text };
        let file = self.current_file.map(path_from);
        let folder = self.current_folder.map(path_from);
        let folder = folder.or_else(|| Some(file.as_ref()?.parent()?.to_owned()));
        let name = self.current_name.map(|name| name_from(Path::new(&name)));
        let mut filters = self.filters.unwrap_or_default();
        let first = self.current_filter.map(|wanted| {
            let known = filters.iter().position(|filter| *filter == wanted);
            known.unwrap_or_else(|| {
                filters.push(wanted);
                filters.len() - 1
            })
        });
        let choices = self.choices.unwrap_or_default().into_iter();
        ChooserRequest {
            title: or_usual(title.to_owned(), usual.0),
            accept_label: or_usual(without_mnemonics(&self.accept_label.unwrap_or_default()), usual.1),
            takes_many: self.multiple.unwrap_or(false) && matches!(purpose, Purpose::OpenFiles | Purpose::OpenFolders),
            purpose,
            folder,
            name: name.or_else(|| file.as_deref().map(name_from)).unwrap_or_default(),
            filters,
            filter: first.unwrap_or(0),
            choices: choices
                .map(|(id, label, values, selected)| Choice {
                    id,
                    label: without_mnemonics(&label),
                    // Without a wish the first value is as good as any.
                    selected: if selected.is_empty() {
                        values
                            .first()
                            .map_or_else(|| "false".to_owned(), |(value, _)| value.clone())
                    } else {
                        selected
                    },
                    values,
                })
                .collect(),
        }
    }
}

/// Stands for one open window, which closes when its input does.
struct RequestObject(Mutex<Option<ChildStdin>>);

#[zbus::interface(name = "org.freedesktop.impl.portal.Request")]
impl RequestObject {
    fn close(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

fn start_window(request: &ChooserRequest) -> io::Result<(Child, ChildStdin)> {
    let mut child = Command::new(env::current_exe()?)
        .arg(CHOOSER_OPTION)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let input = child.stdin.take();
    let mut input = input.ok_or_else(|| io::Error::other("the window has no input"))?;
    let mut line = serde_json::to_vec(request)?;
    line.push(b'\n');
    input.write_all(&line)?;
    Ok((child, input))
}

/// Waits for the window to close and returns what the user chose, if anything.
fn read_answer(mut child: Child) -> io::Result<Option<ChooserAnswer>> {
    let mut text = String::new();
    if let Some(mut output) = child.stdout.take() {
        output.read_to_string(&mut text)?;
    }
    let status = child.wait()?;
    if !status.success() {
        return Err(io::Error::other(format!("the window ended with {status}")));
    }
    if text.is_empty() {
        return Ok(None);
    }
    Ok(Some(serde_json::from_str(&text)?))
}

struct FileChooser;

impl FileChooser {
    async fn choose(
        server: &ObjectServer,
        handle: OwnedObjectPath,
        request: ChooserRequest,
    ) -> fdo::Result<(u32, Results)> {
        let failed = |error: io::Error| fdo::Error::Failed(format!("the window did not open: {error}"));
        let is_opening = matches!(request.purpose, Purpose::OpenFiles | Purpose::OpenFolders);
        let (child, input) = start_window(&request).map_err(failed)?;
        server.at(&handle, RequestObject(Mutex::new(Some(input)))).await?;
        let (sender, answer) = oneshot::channel();
        let waiting = thread::Builder::new().name("chooser".to_owned()).spawn(move || {
            if sender.send(read_answer(child)).is_err() {
                info!("Nobody waits for the files anymore");
            }
        });
        let answer = match waiting {
            Ok(_) => answer.await.unwrap_or_else(|error| Err(io::Error::other(error))),
            Err(error) => Err(error),
        };
        server.remove::<RequestObject, _>(&handle).await?;
        Ok(match answer {
            Ok(Some(answer)) => {
                let results = Results {
                    uris: Some(answer.uris),
                    choices: Some(answer.choices),
                    current_filter: answer.filter,
                    writable: is_opening.then_some(true),
                };
                (CHOSEN, results)
            }
            Ok(None) => (CANCELLED, Results::default()),
            Err(error) => {
                error!(%error, "The user could not choose files");
                (FAILED, Results::default())
            }
        })
    }
}

#[zbus::interface(name = "org.freedesktop.impl.portal.FileChooser")]
impl FileChooser {
    async fn open_file(
        &self,
        handle: OwnedObjectPath,
        _app_id: &str,
        _parent_window: &str,
        title: &str,
        options: Options,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> fdo::Result<(u32, Results)> {
        let purpose = if options.directory == Some(true) {
            Purpose::OpenFolders
        } else {
            Purpose::OpenFiles
        };
        Self::choose(server, handle, options.request(title, purpose)).await
    }

    async fn save_file(
        &self,
        handle: OwnedObjectPath,
        _app_id: &str,
        _parent_window: &str,
        title: &str,
        options: Options,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> fdo::Result<(u32, Results)> {
        Self::choose(server, handle, options.request(title, Purpose::SaveFile)).await
    }

    async fn save_files(
        &self,
        handle: OwnedObjectPath,
        _app_id: &str,
        _parent_window: &str,
        title: &str,
        mut options: Options,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> fdo::Result<(u32, Results)> {
        let files = options.files.take().unwrap_or_default().into_iter();
        let names = files.map(|file| name_from(&path_from(file))).collect();
        Self::choose(server, handle, options.request(title, Purpose::SaveFiles(names))).await
    }
}

/// Serves requests until the session ends.
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    zbus::block_on(async {
        let session = connection::Builder::session()
            .serve_at(PATH, FileChooser)
            .name(NAME)
            .build()
            .await?;
        info!("Programs can ask for files");
        session.closed().await;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter(name: &str) -> FileFilter {
        FileFilter {
            name: name.to_owned(),
            rules: vec![(0, format!("*.{name}"))],
        }
    }

    #[test]
    fn a_request_starts_where_the_program_wants() {
        let options = Options {
            accept_label: Some("_Import __all".to_owned()),
            filters: Some(vec![filter("png"), filter("jpg")]),
            current_filter: Some(filter("jpg")),
            current_file: Some(b"/tmp/old name.jpg\0".to_vec()),
            multiple: Some(true),
            choices: Some(vec![
                ("a".into(), "A".into(), Vec::new(), String::new()),
                ("b".into(), "B".into(), vec![("1".into(), "One".into())], String::new()),
            ]),
            ..Options::default()
        };
        let request = options.request("", Purpose::SaveFile);
        assert_eq!(request.title, "Save File");
        assert_eq!(request.accept_label, "Import _all");
        assert_eq!(request.folder, Some(PathBuf::from("/tmp")));
        assert_eq!((request.name.as_str(), request.filter), ("old name.jpg", 1));
        assert!(!request.takes_many, "one name is for one file");
        let answers: Vec<&str> = request.choices.iter().map(|choice| choice.selected.as_str()).collect();
        assert_eq!(answers, ["false", "1"]);
    }

    #[test]
    fn a_filter_that_is_not_listed_is_added() {
        let options = Options {
            current_filter: Some(filter("gif")),
            ..Options::default()
        };
        let request = options.request("Pick", Purpose::OpenFiles);
        assert_eq!((request.filters, request.filter), (vec![filter("gif")], 0));
        assert_eq!(
            (request.title.as_str(), request.accept_label.as_str()),
            ("Pick", "Open")
        );
    }

    #[test]
    fn a_name_cannot_lead_out_of_the_folder() {
        let options = Options {
            current_name: Some("../../etc/passwd".to_owned()),
            ..Options::default()
        };
        assert_eq!(options.request("", Purpose::SaveFile).name, "passwd");
        assert_eq!(name_from(&path_from(b"/a/..\0".to_vec())), "");
    }
}
