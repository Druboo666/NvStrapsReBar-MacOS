//! The root helper's client. macOS shows its own password dialog and starts the helper as root;
//! the app itself never runs with privilege.

use std::{
    ffi::{CStr, CString, c_char, c_void},
    fs::File,
    io::{BufRead, BufReader, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd, RawFd},
        unix::ffi::OsStrExt,
    },
    path::PathBuf,
    ptr,
    sync::{
        Mutex, TryLockError,
        atomic::{AtomicBool, Ordering},
    },
};

use nvstraps_linux_helper::{
    protocol::{self, ErrorCode, HelloLine, Request, RequestLine, ResponseLine},
    serve::{ConfigurationStore, StoreError},
};
use nvstraps_macos_helper::{effective_user_is_root, nvram::Nvram};

use crate::{
    error::{BackendError, BackendResult},
    firmware::CONFIG_VARIABLE_NAME,
};

const HELPER_NAME: &str = "nvstraps-rebar-macos-helper";

static SESSION: Mutex<Option<Session>> = Mutex::new(None);
/// Whether `SESSION` held a live helper when it was last looked at under the lock.
static SESSION_ACTIVE: AtomicBool = AtomicBool::new(false);

/// A running helper. Dropping it closes the only connection, and the helper exits at end of input.
struct Session {
    reader: BufReader<File>,
    writer: File,
    next_id: u64,
}

impl Session {
    /// Reads the hello line. Wrong protocol version or `privileged == false` is an error.
    fn open(connection: File) -> BackendResult<Self> {
        let writer = connection
            .try_clone()
            .map_err(|error| BackendError::Elevation(error.to_string()))?;
        let mut session = Self {
            reader: BufReader::new(connection),
            writer,
            next_id: 1,
        };
        let line = session.read_line().map_err(BackendError::Elevation)?;
        let hello = serde_json::from_slice::<HelloLine>(&line)
            .map_err(|error| BackendError::Elevation(format!("invalid helper hello: {error}")))?
            .hello;
        if hello.protocol != protocol::PROTOCOL_VERSION {
            return Err(BackendError::Elevation(format!(
                "helper protocol version {} does not match application version {}",
                hello.protocol,
                protocol::PROTOCOL_VERSION
            )));
        }
        if !hello.privileged {
            return Err(BackendError::Elevation(
                "the helper did not obtain administrator rights".into(),
            ));
        }
        Ok(session)
    }

    /// The helper writes only in answer to a request, so between requests a readable connection
    /// means it has ended.
    fn is_live(&self) -> bool {
        let mut poll = libc::pollfd {
            fd: self.writer.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: poll points to one live pollfd, and a zero timeout never blocks.
        unsafe { libc::poll(&mut poll, 1, 0) == 0 }
    }

    /// The outer error means the connection can no longer be used.
    fn call(&mut self, request: Request) -> Result<Result<(), StoreError>, String> {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let mut line = serde_json::to_vec(&RequestLine { id, request })
            .map_err(|error| format!("failed to encode helper request: {error}"))?;
        line.push(b'\n');
        self.writer
            .write_all(&line)
            .map_err(|error| format!("failed to send helper request: {error}"))?;
        let response = serde_json::from_slice::<ResponseLine>(&self.read_line()?)
            .map_err(|error| format!("invalid helper response: {error}"))?;
        if response.id != Some(id) {
            return Err(format!(
                "helper response id {:?} did not match request id {id}",
                response.id
            ));
        }
        match (response.ok, response.error) {
            (true, _) => Ok(Ok(())),
            (false, Some(error)) => Ok(Err(StoreError {
                code: error.code,
                message: error.message,
            })),
            (false, None) => Err("helper returned an error without details".into()),
        }
    }

    fn read_line(&mut self) -> Result<Vec<u8>, String> {
        let mut line = Vec::new();
        let count = (&mut self.reader)
            .take((protocol::MAX_LINE_BYTES + 1) as u64)
            .read_until(b'\n', &mut line)
            .map_err(|error| format!("failed to read from helper: {error}"))?;
        if count == 0 {
            return Err("helper closed its output".into());
        }
        if count > protocol::MAX_LINE_BYTES || line.pop() != Some(b'\n') {
            return Err("helper line is too long or incomplete".into());
        }
        Ok(line)
    }
}

fn store_failure(error: StoreError) -> BackendError {
    match error.code {
        ErrorCode::InvalidConfiguration => BackendError::InvalidConfiguration(error.message),
        ErrorCode::ReadbackMismatch => BackendError::ReadbackMismatch,
        ErrorCode::NotUefi | ErrorCode::Io => BackendError::FirmwareUnavailable {
            name: CONFIG_VARIABLE_NAME,
            reason: error.message,
        },
        ErrorCode::BadRequest => BackendError::Deployment(format!(
            "the helper rejected the request: {}",
            error.message
        )),
    }
}

/// Never waits: `start_session` holds the lock for as long as the password dialog stays open, and
/// every system snapshot asks this on the main thread. A held lock answers with the last state.
pub(crate) fn session_active() -> bool {
    match SESSION.try_lock() {
        Ok(mut guard) => {
            let live = guard.as_ref().is_some_and(Session::is_live);
            if !live {
                *guard = None;
            }
            SESSION_ACTIVE.store(live, Ordering::Release);
            live
        }
        Err(TryLockError::WouldBlock) => SESSION_ACTIVE.load(Ordering::Acquire),
        Err(TryLockError::Poisoned(_)) => false,
    }
}

/// Starts the helper if none is running. Blocks until the user answers the password dialog.
pub(crate) fn start_session() -> BackendResult<()> {
    if effective_user_is_root() {
        return Ok(());
    }
    let mut guard = SESSION.lock().map_err(|_| BackendError::StatePoisoned)?;
    if guard.as_ref().is_some_and(Session::is_live) {
        return Ok(());
    }
    *guard = None;
    SESSION_ACTIVE.store(false, Ordering::Release);
    let session = Session::open(authorization::run_as_root(&helper_path()?)?)?;
    *guard = Some(session);
    SESSION_ACTIVE.store(true, Ordering::Release);
    Ok(())
}

/// The bundle and a build from source both keep the helper beside the application.
fn helper_path() -> BackendResult<PathBuf> {
    let executable =
        std::env::current_exe().map_err(|error| BackendError::Elevation(error.to_string()))?;
    let helper = executable.with_file_name(HELPER_NAME);
    if helper.is_file() {
        Ok(helper)
    } else {
        Err(BackendError::Elevation(format!(
            "the helper program was not found at {}",
            helper.display()
        )))
    }
}

fn request(request: Request, purpose: &'static str) -> BackendResult<()> {
    let mut guard = SESSION.lock().map_err(|_| BackendError::StatePoisoned)?;
    let session = guard
        .as_mut()
        .ok_or(BackendError::AdministratorRequired(purpose))?;
    match session.call(request) {
        Ok(result) => result.map_err(store_failure),
        Err(reason) => {
            *guard = None;
            SESSION_ACTIVE.store(false, Ordering::Release);
            Err(BackendError::FirmwareUnavailable {
                name: CONFIG_VARIABLE_NAME,
                reason,
            })
        }
    }
}

/// Empty data deletes the variable.
pub(crate) fn write_configuration(data: &[u8]) -> BackendResult<()> {
    if effective_user_is_root() {
        let mut nvram = open_nvram()?;
        return if data.is_empty() {
            nvram.delete()
        } else {
            nvram.write(data)
        }
        .map_err(store_failure);
    }
    request(
        if data.is_empty() {
            Request::DeleteConfiguration
        } else {
            Request::WriteConfiguration {
                data_hex: protocol::encode_hex(data),
            }
        },
        "save UEFI settings",
    )
}

pub(crate) fn set_firmware_setup(enabled: bool) -> BackendResult<()> {
    if effective_user_is_root() {
        return open_nvram()?
            .set_firmware_setup(enabled)
            .map_err(store_failure);
    }
    start_session()?;
    request(
        Request::SetFirmwareSetup { enabled },
        "restart into BIOS setup",
    )
}

fn open_nvram() -> BackendResult<Nvram> {
    Nvram::open().map_err(|reason| BackendError::FirmwareUnavailable {
        name: CONFIG_VARIABLE_NAME,
        reason,
    })
}

/// Authorization Services: the system's password dialog, and the start of one program as root.
///
/// `AuthorizationExecuteWithPrivileges` is deprecated in favour of `SMAppService`, which only
/// takes helpers signed with a Developer ID. This app is signed ad hoc, so the old call is the one
/// that works. It is looked up at run time: if a macOS release drops it, saving reports an error
/// and everything else keeps working.
mod authorization {
    use super::*;

    type AuthorizationRef = *mut c_void;
    type OsStatus = i32;
    type Execute = unsafe extern "C" fn(
        AuthorizationRef,
        *const c_char,
        u32,
        *const *mut c_char,
        *mut *mut libc::FILE,
    ) -> OsStatus;

    const SUCCESS: OsStatus = 0;
    const DENIED: OsStatus = -60005;
    const CANCELED: OsStatus = -60006;
    /// kAuthorizationFlagInteractionAllowed | ExtendRights | PreAuthorize
    const ASK: u32 = 1 | 2 | 16;
    const DESTROY_RIGHTS: u32 = 8;
    const RIGHT: &CStr = c"system.privilege.admin";
    const PROMPT: &CStr =
        c"NvStrapsReBar needs administrator rights to save settings in the UEFI firmware.";

    #[repr(C)]
    struct Item {
        name: *const c_char,
        value_length: usize,
        value: *mut c_void,
        flags: u32,
    }

    #[repr(C)]
    struct ItemSet {
        count: u32,
        items: *mut Item,
    }

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn AuthorizationCreate(
            rights: *const ItemSet,
            environment: *const ItemSet,
            flags: u32,
            authorization: *mut AuthorizationRef,
        ) -> OsStatus;
        fn AuthorizationCopyRights(
            authorization: AuthorizationRef,
            rights: *const ItemSet,
            environment: *const ItemSet,
            flags: u32,
            authorized: *mut *mut ItemSet,
        ) -> OsStatus;
        fn AuthorizationFree(authorization: AuthorizationRef, flags: u32) -> OsStatus;
    }

    struct Authorization(AuthorizationRef);

    impl Drop for Authorization {
        fn drop(&mut self) {
            // SAFETY: this value owns the reference.
            unsafe { AuthorizationFree(self.0, DESTROY_RIGHTS) };
        }
    }

    fn check(status: OsStatus) -> BackendResult<()> {
        Err(BackendError::Elevation(match status {
            SUCCESS => return Ok(()),
            CANCELED => "the authorisation dialog was dismissed".into(),
            DENIED => "authorisation was not granted".into(),
            other => format!("macOS authorisation failed with status {other}"),
        }))
    }

    /// Returns the connection to the program's standard input and output.
    pub(super) fn run_as_root(program: &std::path::Path) -> BackendResult<File> {
        // SAFETY: the name is NUL-terminated, and RTLD_DEFAULT searches the loaded images.
        let execute = unsafe {
            libc::dlsym(
                libc::RTLD_DEFAULT,
                c"AuthorizationExecuteWithPrivileges".as_ptr(),
            )
        };
        if execute.is_null() {
            return Err(BackendError::Elevation(
                "this macOS version no longer lets an app start its helper as administrator".into(),
            ));
        }
        // SAFETY: the symbol has had this documented signature since Mac OS X 10.1.
        let execute = unsafe { std::mem::transmute::<*mut c_void, Execute>(execute) };
        let path = CString::new(program.as_os_str().as_bytes())
            .map_err(|error| BackendError::Elevation(error.to_string()))?;

        let mut reference = ptr::null_mut();
        // SAFETY: null rights and environment are allowed, and reference is writable.
        check(unsafe { AuthorizationCreate(ptr::null(), ptr::null(), 0, &mut reference) })?;
        let authorization = Authorization(reference);

        let item = |name: &CStr, value: &CStr| Item {
            name: name.as_ptr(),
            value_length: value.count_bytes(),
            value: value.as_ptr().cast_mut().cast(),
            flags: 0,
        };
        let mut right = item(RIGHT, c"");
        let mut prompt = item(c"prompt", PROMPT);
        let rights = ItemSet {
            count: 1,
            items: &mut right,
        };
        let environment = ItemSet {
            count: 1,
            items: &mut prompt,
        };
        // SAFETY: both sets hold one live item with literal strings; no result set is requested.
        check(unsafe {
            AuthorizationCopyRights(authorization.0, &rights, &environment, ASK, ptr::null_mut())
        })?;

        let arguments = [ptr::null_mut()];
        let mut stream = ptr::null_mut();
        // SAFETY: path is NUL-terminated, the argument list ends in null and stream is writable.
        check(unsafe {
            execute(
                authorization.0,
                path.as_ptr(),
                0,
                arguments.as_ptr(),
                &mut stream,
            )
        })?;
        if stream.is_null() {
            return Err(BackendError::Elevation(
                "macOS returned no connection to the helper".into(),
            ));
        }
        // Nothing has been read through the C stream yet, so its descriptor can be taken over.
        // SAFETY: stream is an open FILE this function owns; the duplicate outlives its close.
        let descriptor: RawFd = unsafe {
            let descriptor = libc::fcntl(libc::fileno(stream), libc::F_DUPFD_CLOEXEC, 0);
            libc::fclose(stream);
            descriptor
        };
        if descriptor < 0 {
            return Err(BackendError::Elevation(
                std::io::Error::last_os_error().to_string(),
            ));
        }
        // SAFETY: descriptor is open and owned by nothing else.
        Ok(unsafe { File::from_raw_fd(descriptor) })
    }
}

#[cfg(test)]
mod tests {
    use std::{os::fd::OwnedFd, os::unix::net::UnixStream, thread};

    use nvstraps_core::config::Config;
    use nvstraps_linux_helper::serve::serve;

    use super::*;

    #[derive(Default)]
    struct FakeStore {
        setup: bool,
        fail: Option<StoreError>,
    }

    impl ConfigurationStore for FakeStore {
        fn write(&mut self, _data: &[u8]) -> Result<(), StoreError> {
            self.fail.clone().map_or(Ok(()), Err)
        }

        fn delete(&mut self) -> Result<(), StoreError> {
            self.fail.clone().map_or(Ok(()), Err)
        }

        fn set_firmware_setup(&mut self, enabled: bool) -> Result<(), StoreError> {
            self.setup = enabled;
            Ok(())
        }
    }

    /// One socket for both directions, which is what macOS gives.
    fn helper(privileged: bool, mut store: FakeStore) -> (File, thread::JoinHandle<FakeStore>) {
        let (client, server) = UnixStream::pair().unwrap();
        let input = BufReader::new(server.try_clone().unwrap());
        let handle = thread::spawn(move || {
            serve(input, server, privileged, &mut store).unwrap();
            store
        });
        (File::from(OwnedFd::from(client)), handle)
    }

    fn write_request() -> Request {
        let config = Config {
            target_pci_bar_size: 1,
            ..Config::default()
        };
        Request::WriteConfiguration {
            data_hex: protocol::encode_hex(&config.encode().unwrap()),
        }
    }

    #[test]
    fn one_connection_carries_requests_and_answers_until_it_is_dropped() {
        let (connection, handle) = helper(true, FakeStore::default());
        let mut session = Session::open(connection).unwrap();
        assert!(session.is_live());
        assert_eq!(session.call(write_request()), Ok(Ok(())));
        assert_eq!(
            session.call(Request::SetFirmwareSetup { enabled: true }),
            Ok(Ok(()))
        );
        assert!(session.is_live());
        drop(session);
        assert!(handle.join().unwrap().setup);
    }

    #[test]
    fn store_errors_keep_the_session_and_reach_the_user() {
        let error = StoreError {
            code: ErrorCode::Io,
            message: "not permitted (0xe00002c1)".into(),
        };
        let (connection, _) = helper(
            true,
            FakeStore {
                fail: Some(error.clone()),
                ..FakeStore::default()
            },
        );
        let mut session = Session::open(connection).unwrap();
        assert_eq!(session.call(write_request()), Ok(Err(error.clone())));
        assert!(session.is_live());
        assert!(store_failure(error).to_string().contains("0xe00002c1"));
    }

    #[test]
    fn a_helper_without_root_or_that_ended_is_refused() {
        let (connection, _) = helper(false, FakeStore::default());
        assert!(matches!(
            Session::open(connection),
            Err(BackendError::Elevation(_))
        ));
        let (client, server) = UnixStream::pair().unwrap();
        drop(server);
        assert!(Session::open(File::from(OwnedFd::from(client))).is_err());
    }

    #[test]
    fn a_helper_that_ends_later_is_noticed() {
        let (client, mut server) = UnixStream::pair().unwrap();
        server
            .write_all(b"{\"hello\":{\"protocol\":1,\"privileged\":true}}\n")
            .unwrap();
        let mut session = Session::open(File::from(OwnedFd::from(client))).unwrap();
        assert!(session.is_live());
        drop(server);
        assert!(!session.is_live());
        assert!(session.call(Request::DeleteConfiguration).is_err());
    }
}
