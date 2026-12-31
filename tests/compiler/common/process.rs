use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitStatus, Output};
use std::thread;
use std::time::{Duration, Instant};

const TEST_TIMEOUT: Duration = Duration::from_secs(20);

unsafe extern "C" {
    fn kill(pid: i32, signal: i32) -> i32;
}

/// Run a child with bounded wall time while draining both output pipes. A
/// scheduler deadlock must fail the test instead of leaving CI stuck forever.
pub(crate) fn output_with_timeout(command: &mut Command) -> Output {
    command.process_group(0);
    let mut child = command
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let stdout_reader = thread::spawn(move || read_all(stdout));
    let stderr_reader = thread::spawn(move || read_all(stderr));
    let (status, timed_out) = wait_with_timeout(&mut child);
    let stdout = stdout_reader.join().unwrap();
    let stderr = stderr_reader.join().unwrap();
    if timed_out {
        panic!(
            "compiled program exceeded {TEST_TIMEOUT:?} and was killed (status {status})\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&stdout),
            String::from_utf8_lossy(&stderr)
        );
    }
    Output {
        status,
        stdout,
        stderr,
    }
}

fn read_all(mut pipe: impl Read) -> Vec<u8> {
    let mut bytes = Vec::new();
    pipe.read_to_end(&mut bytes).unwrap();
    bytes
}

fn wait_with_timeout(child: &mut Child) -> (ExitStatus, bool) {
    let deadline = Instant::now() + TEST_TIMEOUT;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return (status, false);
        }
        if Instant::now() >= deadline {
            let pid = child.id() as i32;
            if pid > 0 {
                // The isolated process group includes the executable started by
                // `vacac --run`; kill the whole group before reaping the driver.
                unsafe {
                    kill(-pid, 9);
                }
            }
            let _ = child.kill();
            let status = child.wait().unwrap();
            return (status, true);
        }
        thread::sleep(Duration::from_millis(5));
    }
}
