//! A scripted transport for tests.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use ud_core::hosts::HostSpec;

use super::{CmdOutput, FixedEnv, StreamExit, StreamIo, Transport, TransportError, TransportEvent};

/// `(host id, argv, input)`.
type InputCall = (String, Vec<String>, Vec<u8>);

type InputHandler =
    dyn Fn(&HostSpec, &[String], &[u8]) -> Result<CmdOutput, TransportError> + Send + Sync;

type Handler = dyn Fn(&HostSpec, &[String]) -> Result<CmdOutput, TransportError> + Send + Sync;

/// A streamed call, as a program runs it: its standard input read as the
/// caller writes it, its standard output reaching the caller as it is
/// written; its exit code.
type StreamHandler = dyn Fn(
        &HostSpec,
        &[String],
        &mut dyn std::io::Read,
        &mut dyn std::io::Write,
    ) -> Result<i32, TransportError>
    + Send
    + Sync;

#[derive(Default)]
struct Counters {
    in_flight: HashMap<String, usize>,
    max: HashMap<String, usize>,
}

/// Answers each call with `handler`, recording calls and per-host
/// concurrency.
pub struct FakeTransport {
    handler: Box<Handler>,
    delay: Duration,
    calls: Mutex<Vec<(String, Vec<String>)>>,
    inputs: Mutex<Vec<InputCall>>,
    input_handler: Option<Box<InputHandler>>,
    stream_handler: Option<Arc<StreamHandler>>,
    counters: Mutex<Counters>,
    events: Option<Box<EventSource>>,
}

type EventSource = dyn Fn() -> Vec<TransportEvent> + Send + Sync;

impl FakeTransport {
    pub fn new(
        handler: impl Fn(&HostSpec, &[String]) -> Result<CmdOutput, TransportError>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        FakeTransport {
            handler: Box::new(handler),
            delay: Duration::ZERO,
            calls: Mutex::new(Vec::new()),
            inputs: Mutex::new(Vec::new()),
            input_handler: None,
            stream_handler: None,
            counters: Mutex::new(Counters::default()),
            events: None,
        }
    }

    /// What [`Transport::take_events`] hands over: whatever `source` gives
    /// each time it is asked.
    pub fn with_events(
        mut self,
        source: impl Fn() -> Vec<TransportEvent> + Send + Sync + 'static,
    ) -> Self {
        self.events = Some(Box::new(source));
        self
    }

    /// Answers calls that pass input with `handler`, which sees the input;
    /// other calls still go to the main handler.
    pub fn with_input_handler(
        mut self,
        handler: impl Fn(&HostSpec, &[String], &[u8]) -> Result<CmdOutput, TransportError>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.input_handler = Some(Box::new(handler));
        self
    }

    /// Answers streamed calls ([`Transport::run_stream`]) with `handler`,
    /// run on a thread of its own as a program would run: it reads the
    /// call's input as the caller writes it (its end once the caller ends
    /// it) and what it writes reaches the caller at once, so the two may
    /// take turns (the account helper's admission, review P221-C2). Its
    /// exit code, or a transport error (a panic is one: the program died);
    /// each call is also in [`FakeTransport::calls`].
    pub fn with_stream_handler(
        mut self,
        handler: impl Fn(
            &HostSpec,
            &[String],
            &mut dyn std::io::Read,
            &mut dyn std::io::Write,
        ) -> Result<i32, TransportError>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.stream_handler = Some(Arc::new(handler));
        self
    }

    /// Each call waits this long before answering.
    pub fn with_delay(mut self, d: Duration) -> Self {
        self.delay = d;
        self
    }

    /// `(host id, argv)` of every call, in call order.
    pub fn calls(&self) -> Vec<(String, Vec<String>)> {
        self.calls.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// `(host id, argv, input)` of every call that passed input; each is
    /// also in [`FakeTransport::calls`].
    pub fn inputs(&self) -> Vec<InputCall> {
        self.inputs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn max_in_flight(&self, host: &str) -> usize {
        let c = self.counters.lock().unwrap_or_else(|p| p.into_inner());
        c.max.get(host).copied().unwrap_or(0)
    }
}

#[async_trait]
impl Transport for FakeTransport {
    fn take_events(&self) -> Vec<TransportEvent> {
        self.events.as_ref().map(|f| f()).unwrap_or_default()
    }

    async fn run(
        &self,
        dest: &HostSpec,
        argv: &[String],
        _env: &FixedEnv,
        _limit: usize,
        _timeout: Duration,
    ) -> Result<CmdOutput, TransportError> {
        self.calls
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((dest.id.clone(), argv.to_vec()));
        {
            let mut c = self.counters.lock().unwrap_or_else(|p| p.into_inner());
            let n = c.in_flight.entry(dest.id.clone()).or_default();
            *n += 1;
            let n = *n;
            let m = c.max.entry(dest.id.clone()).or_default();
            *m = (*m).max(n);
        }
        if !self.delay.is_zero() {
            tokio::time::sleep(self.delay).await;
        }
        let out = (self.handler)(dest, argv);
        let mut c = self.counters.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(n) = c.in_flight.get_mut(&dest.id) {
            *n -= 1;
        }
        out
    }

    async fn run_with_input(
        &self,
        dest: &HostSpec,
        argv: &[String],
        env: &FixedEnv,
        input: &[u8],
        limit: usize,
        timeout: Duration,
    ) -> Result<CmdOutput, TransportError> {
        self.inputs.lock().unwrap_or_else(|p| p.into_inner()).push((
            dest.id.clone(),
            argv.to_vec(),
            input.to_vec(),
        ));
        match &self.input_handler {
            Some(h) => {
                self.calls
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .push((dest.id.clone(), argv.to_vec()));
                h(dest, argv, input)
            }
            None => self.run(dest, argv, env, limit, timeout).await,
        }
    }

    async fn run_stream(
        &self,
        dest: &HostSpec,
        argv: &[String],
        _env: &FixedEnv,
        io: StreamIo,
        _timeout: Duration,
    ) -> Result<StreamExit, TransportError> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        self.calls
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((dest.id.clone(), argv.to_vec()));
        let Some(h) = self.stream_handler.clone() else {
            return Err(TransportError::Refused(
                "this transport cannot stream to a program".into(),
            ));
        };
        let StreamIo {
            mut input,
            mut output,
            limit,
        } = io;
        let (to_program, program_in) = std::sync::mpsc::channel::<Vec<u8>>();
        let (program_out, mut from_program) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
        let (dest, argv) = (dest.clone(), argv.to_vec());
        let program = tokio::task::spawn_blocking(move || {
            let mut r = ChanRead {
                rx: program_in,
                buf: Vec::new(),
                at: 0,
            };
            let mut w = ChanWrite { tx: program_out };
            h(&dest, &argv, &mut r, &mut w)
        });
        // Its input as the caller writes it; ended when the caller ends it,
        // or once the program no longer reads.
        let feed = async move {
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                match input.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if to_program.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        };
        // Its output as it writes it; ended when it ends.
        let pump = async move {
            let io = |e: std::io::Error| TransportError::Io(e.to_string());
            let mut n = 0u64;
            while let Some(b) = from_program.recv().await {
                n += b.len() as u64;
                if n > limit {
                    return Err(TransportError::OutputTooLarge);
                }
                output.write_all(&b).await.map_err(io)?;
            }
            output.shutdown().await.map_err(io)
        };
        let ((), pumped, ran) = tokio::join!(feed, pump, program);
        let code = ran.map_err(|e| TransportError::Io(format!("the program died: {e}")))??;
        pumped?;
        Ok(StreamExit {
            code: Some(code),
            stderr: String::new(),
        })
    }
}

/// The program's standard input in a streamed call: what the caller wrote,
/// as it arrives; its end once the caller ends it.
struct ChanRead {
    rx: std::sync::mpsc::Receiver<Vec<u8>>,
    buf: Vec<u8>,
    at: usize,
}

impl std::io::Read for ChanRead {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        while self.at == self.buf.len() {
            match self.rx.recv() {
                Ok(b) => {
                    self.buf = b;
                    self.at = 0;
                }
                Err(_) => return Ok(0),
            }
        }
        let n = out.len().min(self.buf.len() - self.at);
        out[..n].copy_from_slice(&self.buf[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// The program's standard output in a streamed call: each write reaches
/// the caller; a caller gone is a broken pipe.
struct ChanWrite {
    tx: tokio::sync::mpsc::UnboundedSender<Vec<u8>>,
}

impl std::io::Write for ChanWrite {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.tx
            .send(b.to_vec())
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::BrokenPipe))?;
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
