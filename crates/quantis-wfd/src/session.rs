//! The Wi-Fi Display source side of the RTSP control session (M1 to M16).
//!
//! The sink connects to us on TCP 7236. We then: M1 ask its OPTIONS, answer
//! its OPTIONS (M2), M3 read its capabilities, M4 set the formats, M5 trigger
//! SETUP; it sends SETUP (M6) and PLAY (M7). After that we keep the session
//! alive (M16) and answer IDR requests until either side tears down.

use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::net::tcp::OwnedWriteHalf;
use tokio::sync::{mpsc, watch};

use crate::Error;
use crate::params::{self, Audio, VideoChoice};
use crate::rtsp::{self, Message, Request, Response};

const WFD_URI: &str = "rtsp://localhost/wfd1.0";
const PUBLIC: &str = "org.wfa.wfd1.0, SETUP, TEARDOWN, PLAY, PAUSE, GET_PARAMETER, SET_PARAMETER";
const SESSION_TIMEOUT: u64 = 30;
const REPLY_TIMEOUT: Duration = Duration::from_secs(10);
/// Port we claim for RTCP. Quantis does not read RTCP; some sinks want a
/// value anyway.
const SERVER_PORT: u16 = 19100;

/// Settings for one session.
#[derive(Debug, Clone)]
pub struct Config {
    /// Our address on the P2P link, for the presentation URL.
    pub source_ip: Ipv4Addr,
    /// Highest video height to offer.
    pub max_height: u32,
    /// Send audio if the sink takes AAC.
    pub audio: bool,
}

/// What the sink agreed to; start streaming when this arrives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Play {
    pub sink: IpAddr,
    pub rtp_port: u16,
    pub video: VideoChoice,
    pub audio: Option<Audio>,
}

/// Things the caller must act on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Start sending MPEG-TS over RTP to `sink:rtp_port`.
    Play(Play),
    /// Send a key frame now.
    IdrRequest,
    /// The sink paused or resumed.
    Paused(bool),
}

#[derive(Default)]
struct State {
    got_options: bool,
    setup_port: Option<u16>,
    playing: bool,
    torn_down: bool,
}

struct Conn {
    rx: mpsc::Receiver<Result<Message, Error>>,
    writer: OwnedWriteHalf,
    cseq: u32,
    session_id: String,
    state: State,
    events: mpsc::Sender<Event>,
    log: bool,
}

impl Conn {
    async fn send(&mut self, text: String) -> Result<(), Error> {
        if self.log {
            eprintln!(">>> {}", text.replace("\r\n", "\n    "));
        }
        self.writer.write_all(text.as_bytes()).await?;
        Ok(())
    }

    async fn next(&mut self) -> Result<Message, Error> {
        match self.rx.recv().await {
            Some(Ok(m)) => {
                if self.log {
                    eprintln!("<<< {m:?}");
                }
                Ok(m)
            }
            Some(Err(e)) => Err(e),
            None => Err(Error::Closed),
        }
    }

    /// Sends a request and waits for its response, answering requests from
    /// the sink that arrive meanwhile.
    async fn request(&mut self, req: Request) -> Result<Response, Error> {
        self.cseq += 1;
        let cseq = self.cseq;
        self.send(req.encode(cseq)).await?;
        let method = req.method.clone();
        tokio::time::timeout(REPLY_TIMEOUT, async {
            loop {
                match self.next().await? {
                    Message::Response(r) if r.cseq() == Some(cseq) => {
                        return if r.status == 200 {
                            Ok(r)
                        } else {
                            Err(Error::Refused(method.clone(), r.status))
                        };
                    }
                    Message::Response(_) => {}
                    Message::Request(q) => self.handle(q).await?,
                }
            }
        })
        .await
        .map_err(|_| Error::Timeout(method))?
    }

    /// Reads and answers requests until `done` holds.
    async fn wait_for(&mut self, what: &str, done: fn(&State) -> bool) -> Result<(), Error> {
        tokio::time::timeout(Duration::from_secs(15), async {
            while !done(&self.state) {
                if let Message::Request(q) = self.next().await? {
                    self.handle(q).await?;
                }
            }
            Ok(())
        })
        .await
        .map_err(|_| Error::Timeout(what.into()))?
    }

    /// Answers one request from the sink.
    async fn handle(&mut self, q: Request) -> Result<(), Error> {
        let cseq = q.cseq().unwrap_or(0);
        let session = format!("{};timeout={SESSION_TIMEOUT}", self.session_id);
        let reply = match q.method.as_str() {
            "OPTIONS" => {
                self.state.got_options = true;
                Response::ok().header("Public", PUBLIC)
            }
            "SETUP" => {
                let transport = q.get("Transport").unwrap_or_default().to_string();
                self.state.setup_port = client_port(&transport);
                let port = self.state.setup_port.unwrap_or(0);
                Response::ok().header("Session", session).header(
                    "Transport",
                    format!(
                        "RTP/AVP/UDP;unicast;client_port={port};server_port={SERVER_PORT}-{}",
                        SERVER_PORT + 1
                    ),
                )
            }
            "PLAY" => {
                let resume = self.state.playing;
                self.state.playing = true;
                if resume {
                    let _ = self.events.send(Event::Paused(false)).await;
                }
                Response::ok().header("Session", session)
            }
            "PAUSE" => {
                let _ = self.events.send(Event::Paused(true)).await;
                Response::ok().header("Session", session)
            }
            "TEARDOWN" => {
                self.state.torn_down = true;
                Response::ok().header("Session", session)
            }
            "GET_PARAMETER" => Response::ok(),
            "SET_PARAMETER" => {
                let p = rtsp::parse_parameters(&q.body);
                if p.iter().any(|(k, _)| k == "wfd_idr_request") {
                    let _ = self.events.send(Event::IdrRequest).await;
                }
                Response::ok()
            }
            _ => Response::status(501, "Not Implemented"),
        };
        self.send(reply.encode(cseq)).await
    }
}

/// `client_port=19000` or `client_port=19000-19001` from a Transport header.
fn client_port(transport: &str) -> Option<u16> {
    transport
        .split(';')
        .find_map(|p| p.trim().strip_prefix("client_port="))
        .and_then(|v| v.split('-').next())
        .and_then(|v| v.parse().ok())
}

/// Runs a session on an accepted connection from the sink. Returns when the
/// sink tears down or drops the connection, or after `stop` turns true (then
/// we ask the sink to tear down first).
pub async fn run(
    stream: TcpStream,
    config: Config,
    events: mpsc::Sender<Event>,
    mut stop: watch::Receiver<bool>,
) -> Result<(), Error> {
    let sink = stream.peer_addr()?.ip();
    let (read, writer) = stream.into_split();
    let (tx, rx) = mpsc::channel(16);
    let reader = tokio::spawn(async move {
        let mut read = BufReader::new(read);
        loop {
            match rtsp::read_message(&mut read).await {
                Ok(Some(m)) => {
                    if tx.send(Ok(m)).await.is_err() {
                        break;
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    let _ = tx.send(Err(e)).await;
                    break;
                }
            }
        }
    });

    let mut c = Conn {
        rx,
        writer,
        cseq: 0,
        session_id: format!("{:08X}", std::process::id() ^ 0x5157_4e54),
        state: State::default(),
        events,
        log: std::env::var_os("QUANTIS_RTSP_LOG").is_some(),
    };
    let result = negotiate_and_serve(&mut c, sink, &config, &mut stop).await;
    reader.abort();
    result
}

async fn negotiate_and_serve(
    c: &mut Conn,
    sink: IpAddr,
    config: &Config,
    stop: &mut watch::Receiver<bool>,
) -> Result<(), Error> {
    // M1
    let r = c
        .request(Request::new("OPTIONS", "*").header("Require", "org.wfa.wfd1.0"))
        .await?;
    if !r
        .get("Public")
        .unwrap_or_default()
        .contains("org.wfa.wfd1.0")
    {
        return Err(Error::Protocol(
            "the receiver does not speak Wi-Fi Display 1.0".into(),
        ));
    }
    // M2
    c.wait_for("the receiver's OPTIONS", |s| s.got_options)
        .await?;
    // M3
    let r = c
        .request(
            Request::new("GET_PARAMETER", WFD_URI)
                .parameters("wfd_video_formats\r\nwfd_audio_codecs\r\nwfd_client_rtp_ports\r\n"),
        )
        .await?;
    let caps = rtsp::parse_parameters(&r.body);
    let get = |k: &str| caps.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    let video = params::choose_video(
        &params::parse_video_formats(get("wfd_video_formats").unwrap_or("none")),
        config.max_height,
    )
    .ok_or_else(|| Error::Protocol("no usable video format".into()))?;
    let audio = if config.audio {
        params::choose_audio(get("wfd_audio_codecs").unwrap_or("none"))
    } else {
        None
    };
    let rtp_port = get("wfd_client_rtp_ports")
        .and_then(params::parse_rtp_port)
        .ok_or_else(|| Error::Protocol("the receiver sent no RTP port".into()))?;

    // M4
    let mut body = format!("wfd_video_formats: {}\r\n", video.descriptor());
    if let Some(a) = audio {
        body += &format!("wfd_audio_codecs: {}\r\n", a.descriptor());
    }
    body += &format!(
        "wfd_presentation_URL: rtsp://{}/wfd1.0/streamid=0 none\r\n\
         wfd_client_rtp_ports: RTP/AVP/UDP;unicast {rtp_port} 0 mode=play\r\n",
        config.source_ip
    );
    c.request(Request::new("SET_PARAMETER", WFD_URI).parameters(body))
        .await?;
    // M5
    c.request(Request::new("SET_PARAMETER", WFD_URI).parameters("wfd_trigger_method: SETUP\r\n"))
        .await?;
    // M6, M7
    c.wait_for("SETUP and PLAY from the receiver", |s| s.playing)
        .await?;
    let play = Play {
        sink,
        rtp_port: c.state.setup_port.unwrap_or(rtp_port),
        video,
        audio,
    };
    let _ = c.events.send(Event::Play(play)).await;

    // Streaming: keep alive, answer requests, stop on request.
    let mut keepalive = tokio::time::interval(Duration::from_secs(SESSION_TIMEOUT - 10));
    keepalive.tick().await;
    loop {
        if c.state.torn_down {
            return Ok(());
        }
        tokio::select! {
            m = c.next() => match m {
                Ok(Message::Request(q)) => c.handle(q).await?,
                Ok(Message::Response(_)) => {}
                Err(Error::Closed) => return Ok(()),
                Err(e) => return Err(e),
            },
            _ = keepalive.tick() => {
                // M16: an empty GET_PARAMETER; the reply arrives above.
                c.cseq += 1;
                let text = Request::new("GET_PARAMETER", WFD_URI).encode(c.cseq);
                c.send(text).await?;
            }
            _ = stop.changed() => {
                // Ask the sink to tear down (M5 with TEARDOWN), then give it
                // a moment to send TEARDOWN.
                c.cseq += 1;
                let text = Request::new("SET_PARAMETER", WFD_URI)
                    .parameters("wfd_trigger_method: TEARDOWN\r\n")
                    .encode(c.cseq);
                c.send(text).await?;
                let _ = tokio::time::timeout(Duration::from_secs(3), async {
                    while !c.state.torn_down {
                        match c.next().await {
                            Ok(Message::Request(q)) => c.handle(q).await?,
                            Ok(_) => {}
                            Err(_) => break,
                        }
                    }
                    Ok::<_, Error>(())
                })
                .await;
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpListener;

    #[test]
    fn parses_client_ports() {
        assert_eq!(
            client_port("RTP/AVP/UDP;unicast;client_port=19000"),
            Some(19000)
        );
        assert_eq!(
            client_port("RTP/AVP/UDP;unicast;client_port=1028-1029"),
            Some(1028)
        );
        assert_eq!(client_port("RTP/AVP/UDP;unicast"), None);
    }

    async fn next_req<R: tokio::io::AsyncBufRead + Unpin>(r: &mut R) -> Request {
        match rtsp::read_message(r).await.unwrap().unwrap() {
            Message::Request(q) => q,
            Message::Response(x) => panic!("unexpected response {x:?}"),
        }
    }

    /// A fake sink that walks the whole handshake against `run`.
    #[tokio::test]
    async fn full_handshake_with_a_fake_sink() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let sink = tokio::spawn(async move {
            let stream = TcpStream::connect(addr).await.unwrap();
            let (r, mut w) = stream.into_split();
            let mut r = tokio::io::BufReader::new(r);

            // M1
            let q = next_req(&mut r).await;
            assert_eq!(q.method, "OPTIONS");
            w.write_all(
                Response::ok()
                    .header("Public", "org.wfa.wfd1.0, GET_PARAMETER, SET_PARAMETER")
                    .encode(q.cseq().unwrap())
                    .as_bytes(),
            )
            .await
            .unwrap();
            // M2
            w.write_all(
                Request::new("OPTIONS", "*")
                    .header("Require", "org.wfa.wfd1.0")
                    .encode(1)
                    .as_bytes(),
            )
            .await
            .unwrap();
            // Our reply to M2, then M3.
            let mut sink_rx = Vec::new();
            loop {
                match rtsp::read_message(&mut r).await.unwrap().unwrap() {
                    Message::Response(resp) => {
                        assert!(resp.get("Public").unwrap().contains("SETUP"));
                    }
                    Message::Request(q) => {
                        sink_rx.push(q);
                        break;
                    }
                }
            }
            let q = sink_rx.pop().unwrap();
            assert_eq!(q.method, "GET_PARAMETER");
            let mut resp = Response::ok();
            resp.body = "wfd_video_formats: 00 00 01 10 0001FFFF 00000000 00000000 00 0000 0000 00 none none\r\n\
                         wfd_audio_codecs: LPCM 00000003 00, AAC 00000001 00\r\n\
                         wfd_client_rtp_ports: RTP/AVP/UDP;unicast 19000 0 mode=play\r\n"
                .into();
            w.write_all(resp.encode(q.cseq().unwrap()).as_bytes())
                .await
                .unwrap();
            // M4
            let q = next_req(&mut r).await;
            assert!(q.body.contains("wfd_video_formats: 00 00 01 10 00000080"));
            assert!(q.body.contains("wfd_audio_codecs: AAC 00000001 00"));
            assert!(q.body.contains("rtsp://10.0.0.5/wfd1.0/streamid=0 none"));
            w.write_all(Response::ok().encode(q.cseq().unwrap()).as_bytes())
                .await
                .unwrap();
            // M5
            let q = next_req(&mut r).await;
            assert!(q.body.contains("wfd_trigger_method: SETUP"));
            w.write_all(Response::ok().encode(q.cseq().unwrap()).as_bytes())
                .await
                .unwrap();
            // M6
            w.write_all(
                Request::new("SETUP", "rtsp://10.0.0.5/wfd1.0/streamid=0")
                    .header("Transport", "RTP/AVP/UDP;unicast;client_port=19000")
                    .encode(2)
                    .as_bytes(),
            )
            .await
            .unwrap();
            match rtsp::read_message(&mut r).await.unwrap().unwrap() {
                Message::Response(resp) => {
                    assert_eq!(resp.status, 200);
                    assert!(resp.get("Session").unwrap().ends_with(";timeout=30"));
                }
                Message::Request(q) => panic!("expected the SETUP reply, got {q:?}"),
            }
            // M7
            w.write_all(
                Request::new("PLAY", "rtsp://10.0.0.5/wfd1.0/streamid=0")
                    .encode(3)
                    .as_bytes(),
            )
            .await
            .unwrap();
            // PLAY reply, then the TEARDOWN trigger once the source stops.
            let _ = rtsp::read_message(&mut r).await.unwrap();
            let q = next_req(&mut r).await;
            assert!(q.body.contains("wfd_trigger_method: TEARDOWN"));
            w.write_all(
                Request::new("TEARDOWN", "rtsp://10.0.0.5/wfd1.0/streamid=0")
                    .encode(4)
                    .as_bytes(),
            )
            .await
            .unwrap();
        });

        let (stream, _) = listener.accept().await.unwrap();
        let (tx, mut events) = mpsc::channel(8);
        let (stop_tx, stop_rx) = watch::channel(false);
        let config = Config {
            source_ip: "10.0.0.5".parse().unwrap(),
            max_height: 1080,
            audio: true,
        };
        let session = tokio::spawn(run(stream, config, tx, stop_rx));
        let Event::Play(play) = events.recv().await.unwrap() else {
            panic!("expected Play")
        };
        assert_eq!(play.rtp_port, 19000);
        assert_eq!(play.video.mode.height, 1080);
        assert_eq!(play.audio, Some(Audio::Aac));
        stop_tx.send(true).unwrap();
        session.await.unwrap().unwrap();
        sink.await.unwrap();
    }
}
