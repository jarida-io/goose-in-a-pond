//! The setup channel over classic Bluetooth (`pond-setup-channel.md`, "Classic Bluetooth"): the
//! same sessions as BLE on a byte stream, for a phone that is already bonded with the pond. Nothing
//! here names an OS; each OS's listener hands its accepted streams to [`serve`].

use std::io;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::setup_channel::framing::{MAX_ATT_MTU, MAX_CHUNK_LEN};
use crate::setup_channel::{ChannelBusy, SessionEnd, SessionHandle, SetupChannel};

/// The RFCOMM service a bonded phone looks up over SDP.
pub const CLASSIC_SERVICE_UUID: u128 = 0x9c261256_10c4_423a_9244_c5dbbd9e342c;
pub const CLASSIC_SERVICE_UUID_STR: &str = "9c261256-10c4-423a-9244-c5dbbd9e342c";

/// A phone that stops reading must not hold the pond's only session for longer than this.
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

/// Runs one session over `stream` until either end finishes, and says why it ended. `None` means
/// the link went first.
///
/// RFCOMM keeps order but not boundaries, and the channel's framing needs both: each chunk goes
/// out behind a two-byte big-endian length, both ways.
pub async fn serve<S>(channel: &SetupChannel, stream: S) -> Result<Option<SessionEnd>, ChannelBusy>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let SessionHandle {
        writer,
        mut notifications,
    } = channel.open()?;
    // There is no ATT here; this only asks the session for its largest chunks.
    if writer.set_att_mtu(MAX_ATT_MTU).await.is_err() {
        return Ok(notifications.end());
    }
    let (mut from_phone, mut to_phone) = tokio::io::split(stream);
    // One future for the whole session: a read cancelled between a length and its bytes would lose
    // its place in the stream.
    let receive = async {
        loop {
            let chunk = read_chunk(&mut from_phone).await?;
            if writer.write(&chunk).await.is_err() {
                return Ok::<(), io::Error>(());
            }
        }
    };
    tokio::pin!(receive);
    let mut receiving = true;
    loop {
        tokio::select! {
            // An answer already queued is sent before a hang-up is acted on.
            biased;
            chunk = notifications.next() => match chunk {
                Some(chunk) => {
                    let sent = tokio::time::timeout(WRITE_TIMEOUT, write_chunk(&mut to_phone, &chunk));
                    match sent.await {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) => {
                            tracing::debug!(%error, "the phone's classic Bluetooth link failed");
                            return Ok(None);
                        }
                        Err(_) => {
                            tracing::warn!(kind = "classic_write_stalled", "the phone stopped reading over classic Bluetooth; ending its session");
                            return Ok(None);
                        }
                    }
                }
                None => return Ok(notifications.end()),
            },
            result = &mut receive, if receiving => {
                receiving = false;
                if let Err(error) = result {
                    tracing::debug!(%error, "the phone's classic Bluetooth link closed");
                    return Ok(None);
                }
            }
        }
    }
}

async fn read_chunk(stream: &mut (impl AsyncRead + Unpin)) -> io::Result<Vec<u8>> {
    let len = usize::from(stream.read_u16().await?);
    if len == 0 || len > MAX_CHUNK_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("a chunk of {len} bytes"),
        ));
    }
    let mut chunk = vec![0; len];
    stream.read_exact(&mut chunk).await?;
    Ok(chunk)
}

async fn write_chunk(stream: &mut (impl AsyncWrite + Unpin), chunk: &[u8]) -> io::Result<()> {
    let len = u16::try_from(chunk.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "a chunk over 64 KiB"))?;
    // One write, so a length never travels in a packet of its own.
    let mut framed = Vec::with_capacity(2 + chunk.len());
    framed.extend_from_slice(&len.to_be_bytes());
    framed.extend_from_slice(chunk);
    stream.write_all(&framed).await?;
    stream.flush().await
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};
    use tokio::io::DuplexStream;

    use super::*;
    use crate::ble::{uuid_string, ADVERTISED_UUID_PREFIX};
    use crate::setup_channel::framing::{self, Reassembler};
    use crate::test_support::test_pond;

    fn connect(
        channel: &SetupChannel,
    ) -> (
        DuplexStream,
        tokio::task::JoinHandle<Result<Option<SessionEnd>, ChannelBusy>>,
    ) {
        let (phone, pond) = tokio::io::duplex(64 * 1024);
        let channel = channel.clone();
        (
            phone,
            tokio::spawn(async move { serve(&channel, pond).await }),
        )
    }

    /// `message` as the phone puts it on the stream, every chunk behind its length.
    fn on_the_wire(message: &Value, att_mtu: u16) -> Vec<u8> {
        framing::split(message.to_string().as_bytes(), att_mtu)
            .unwrap()
            .into_iter()
            .flat_map(|chunk| [&(chunk.len() as u16).to_be_bytes()[..], &chunk].concat())
            .collect()
    }

    async fn answer(phone: &mut DuplexStream) -> Value {
        let mut reader = Reassembler::new();
        loop {
            let chunk = read_chunk(phone).await.unwrap();
            if let Some(message) = reader.push(&chunk).unwrap() {
                return serde_json::from_slice(&message).unwrap();
            }
        }
    }

    fn hello(id: u32) -> Value {
        json!({"id": id, "type": "hello"})
    }

    #[test]
    fn the_uuid_is_the_specs_and_never_reads_as_a_ble_advertisement() {
        assert_eq!(uuid_string(CLASSIC_SERVICE_UUID), CLASSIC_SERVICE_UUID_STR);
        assert_ne!(CLASSIC_SERVICE_UUID & !0xffff, ADVERTISED_UUID_PREFIX);
    }

    #[tokio::test]
    async fn a_phone_is_answered_over_a_stream() {
        let pond = test_pond();
        let (mut phone, _session) = connect(&pond.channel);
        phone.write_all(&on_the_wire(&hello(1), 517)).await.unwrap();
        let reply = answer(&mut phone).await;
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(reply["pond_id"], "7f3a");
    }

    #[tokio::test]
    async fn requests_that_arrive_run_together_or_a_byte_at_a_time_are_both_read() {
        let pond = test_pond();
        let (mut phone, _session) = connect(&pond.channel);
        let together = [on_the_wire(&hello(1), 23), on_the_wire(&hello(2), 517)].concat();
        phone.write_all(&together).await.unwrap();
        assert_eq!(answer(&mut phone).await["id"], 1);
        assert_eq!(answer(&mut phone).await["id"], 2);
        for byte in on_the_wire(&hello(3), 517) {
            phone.write_all(&[byte]).await.unwrap();
            tokio::task::yield_now().await;
        }
        assert_eq!(answer(&mut phone).await["id"], 3);
    }

    #[tokio::test]
    async fn a_second_phone_is_refused_and_a_hang_up_frees_the_channel() {
        let pond = test_pond();
        let (mut phone, session) = connect(&pond.channel);
        phone.write_all(&on_the_wire(&hello(1), 517)).await.unwrap();
        answer(&mut phone).await;
        let (_second, refused) = connect(&pond.channel);
        assert_eq!(refused.await.unwrap(), Err(ChannelBusy));
        drop(phone);
        assert_eq!(session.await.unwrap(), Ok(None));
        tokio::time::timeout(Duration::from_secs(1), async {
            while pond.channel.is_session_open() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the hung-up phone still held the channel");
    }

    #[tokio::test]
    async fn a_chunk_length_no_phone_sends_ends_the_session() {
        for length in [0u16, MAX_CHUNK_LEN as u16 + 1, u16::MAX] {
            let pond = test_pond();
            let (mut phone, session) = connect(&pond.channel);
            phone.write_all(&length.to_be_bytes()).await.unwrap();
            assert_eq!(session.await.unwrap(), Ok(None), "length {length}");
        }
    }

    #[tokio::test]
    async fn the_households_switch_refuses_a_phone_here_too() {
        let pond = test_pond();
        pond.channel.set_accepting(false);
        let (_phone, session) = connect(&pond.channel);
        assert_eq!(session.await.unwrap(), Err(ChannelBusy));
    }

    #[tokio::test(start_paused = true)]
    async fn a_phone_that_stops_reading_loses_the_session() {
        let pond = test_pond();
        let (mut phone, far) = tokio::io::duplex(64);
        let channel = pond.channel.clone();
        let session = tokio::spawn(async move { serve(&channel, far).await });
        phone.write_all(&on_the_wire(&hello(1), 517)).await.unwrap();
        assert_eq!(session.await.unwrap(), Ok(None));
    }
}
