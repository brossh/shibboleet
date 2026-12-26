//! The console with the PowerShell of this computer. It speaks the same protocol on its
//! standard input and output; only the way over the network is missing.
#![cfg(windows)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};
use winrm_client::{prepare, run, Input, Output, Problem};

#[derive(Default)]
struct Window(Mutex<String>, Mutex<Vec<String>>);

impl Output for Window {
    fn write(&self, text: &str) { self.0.lock().unwrap().push_str(text); }
    fn progress(&self, text: Option<String>) { self.1.lock().unwrap().extend(text); }
}

struct Session { window: Arc<Window>, keys: UnboundedSender<Input>, ends: tokio::task::JoinHandle<Result<(), Problem>>, _process: tokio::process::Child }

impl Session {
    async fn open() -> Self {
        let mut process = tokio::process::Command::new("powershell.exe").args(["-Version", "5.1", "-s", "-NoLogo", "-NoProfile"])
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).kill_on_drop(true).spawn().unwrap();
        let window = Arc::new(Window::default());
        let (console, builder) = prepare((60, 20), window.clone());
        let transport = psrp_rs::stdio::transport(process.stdout.take().unwrap(), process.stdin.take().unwrap());
        let pool = tokio::time::timeout(Duration::from_secs(40), builder.open(transport)).await.unwrap().unwrap();
        let (keys, mut keyboard) = unbounded_channel();
        let ends = tokio::spawn(async move { run(pool, console, &mut keyboard).await });
        let session = Self { window, keys, ends, _process: process };
        session.until("PS ").await;
        session
    }

    fn keys(&self, text: &str) { self.keys.send(Input::Keys(text.as_bytes().to_vec())).unwrap(); }

    /// Wait for this text, and forget everything up to it.
    async fn until(&self, text: &str) -> String {
        for _ in 0..750 {
            {
                let mut shown = self.window.0.lock().unwrap();
                if let Some(at) = shown.find(text) { return shown.drain(..at + text.len()).collect(); }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("no {text:?} in {:?}", self.window.0.lock().unwrap());
    }

    /// Type a line and take what is shown up to the next prompt.
    async fn line(&self, line: &str) -> String {
        self.keys(&format!("{line}\r"));
        self.until("\r\n").await;
        self.until("\x1b[JPS ").await
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn commands_keep_their_state_and_show_what_powershell_shows() {
    let s = Session::open().await;
    s.line("$x = 40; cd $env:SystemRoot").await;
    let shown = s.line("$x + 2; Get-Location; 'Привет'").await;
    assert!(shown.contains("42\r\n") && shown.contains("Path") && shown.contains("Привет\r\n"), "{shown:?}");
    // Once, in its colour, and with the word PowerShell puts in front.
    let shown = s.line("Write-Host red -ForegroundColor Red; Write-Warning careful; Write-Host plain").await;
    assert_eq!(shown.matches("careful").count(), 1, "{shown:?}");
    assert!(shown.contains("\x1b[91mred") && shown.contains("WARNING: careful") && shown.contains("plain\r\n"), "{shown:?}");
    let shown = s.line("Get-Item C:\\no-such-file; 'after'").await;
    assert!(shown.contains("\x1b[91m") && shown.contains("no-such-file") && shown.contains("after\r\n"), "{shown:?}");
    let shown = s.line("throw 'broken'").await;
    assert!(shown.contains("broken"), "{shown:?}");
    // The width of the window.
    s.keys.send(Input::Resize(40, 20)).unwrap();
    let shown = s.line("'{0}' -f $Host.UI.RawUI.BufferSize.Width").await;
    assert!(shown.contains("40\r\n"), "{shown:?}");
    let shown = s.line("Write-Progress -Activity Copying -Status half -PercentComplete 50").await;
    assert!(!shown.contains("Copying"), "{shown:?}");
    assert!(s.window.1.lock().unwrap().iter().any(|p| p == "Copying · half · 50%"));
    s.keys("exit\r");
    assert_eq!(tokio::time::timeout(Duration::from_secs(10), s.ends).await.unwrap().unwrap(), Ok(()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blocks_questions_tab_and_stop() {
    let s = Session::open().await;
    s.keys("foreach ($i in 1..2) {\r");
    s.until(">> ").await;
    s.keys("\"<$i>\"\r");
    s.until("\x1b[J>> ").await;
    let shown = s.line("}").await;
    assert!(shown.contains("<1>\r\n<2>\r\n"), "{shown:?}");

    s.keys("$n = Read-Host Name; \"[$n]\"\r");
    s.until("Name: ").await;
    s.keys("anna\r");
    s.until("[anna]").await;
    s.until("\x1b[JPS ").await;

    s.keys("$p = Read-Host Word -AsSecureString; (New-Object pscredential 'u',$p).GetNetworkCredential().Password.Length\r");
    s.until("Word: ").await;
    s.keys("s3cret\r");
    let shown = s.until("\x1b[JPS ").await;
    assert!(shown.contains("******") && !shown.contains("s3cret") && shown.contains("6\r\n"), "{shown:?}");

    s.keys("function g { param([Parameter(Mandatory)][int]$n, [Parameter(Mandatory)][string[]]$l, [Parameter(Mandatory)][pscredential]$c) \"$($n + 1) $l $($c.UserName) $($c.Password.Length)\" }; g\r");
    for (question, answer) in [("n: ", "4"), ("l[0]: ", "a"), ("l[1]: ", "b"), ("l[2]: ", ""), ("User: ", "bob"), ("Password for bob: ", "word")] {
        s.until(question).await;
        s.keys(&format!("{answer}\r"));
    }
    s.until("5 a b bob 4\r\n").await;
    s.until("\x1b[JPS ").await;

    s.keys("function f { [CmdletBinding(SupportsShouldProcess, ConfirmImpact='High')] param() if ($PSCmdlet.ShouldProcess('it')) { 'done' } }; f\r");
    s.until("[Y] Yes").await;
    s.keys("y\r");
    s.until("done\r\n").await;
    s.until("\x1b[JPS ").await;

    s.keys("Get-ChildIt\t");
    s.until("Get-ChildItem").await;
    s.keys("\x03");
    s.until("\x1b[JPS ").await;

    // Output comes while the command runs, and what is typed ahead waits.
    s.keys("'started'; Start-Sleep 60; 'never'\r");
    s.until("started\r\n").await;
    let shown = { s.keys("\x03"); s.until("\x1b[JPS ").await };
    assert!(shown.contains("^C") && !shown.contains("never"), "{shown:?}");
    s.keys("Start-Sleep -Milliseconds 300\r'ahead'\r");
    s.until("ahead\r\n").await;

    // A window that is closed does not wait for its command.
    s.keys("Start-Sleep 60\r");
    s.until("Start-Sleep 60").await;
    s.keys.send(Input::Close).unwrap();
    assert_eq!(tokio::time::timeout(Duration::from_secs(15), s.ends).await.unwrap().unwrap(), Ok(()));
}
