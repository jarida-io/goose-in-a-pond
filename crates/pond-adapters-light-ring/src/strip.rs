//! Where a frame's bytes go: an SPI device or a serial port.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use crate::render::Rgb;

pub trait Strip: Send {
    fn write(&mut self, frame: &[Rgb]) -> io::Result<()>;
}

/// spidev sends one `write` as one transfer, up to its `bufsiz` (4096 bytes unless raised).
pub struct Spi {
    file: File,
    encode: fn(&[Rgb]) -> Vec<u8>,
}

impl Spi {
    pub fn open(device: &Path, hz: u32, encode: fn(&[Rgb]) -> Vec<u8>) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).open(device)?;
        configure_spi(&file, hz)?;
        Ok(Self { file, encode })
    }
}

impl Strip for Spi {
    fn write(&mut self, frame: &[Rgb]) -> io::Result<()> {
        self.file.write_all(&(self.encode)(frame))
    }
}

#[cfg(target_os = "linux")]
fn configure_spi(file: &File, hz: u32) -> io::Result<()> {
    use std::os::fd::AsRawFd;

    // _IOW('k', nr, size) from linux/spi/spidev.h.
    const fn iow(nr: u64, size: u64) -> u64 {
        (1 << 30) | (size << 16) | ((b'k' as u64) << 8) | nr
    }
    const SPI_IOC_WR_MODE: u64 = iow(1, 1);
    const SPI_IOC_WR_BITS_PER_WORD: u64 = iow(3, 1);
    const SPI_IOC_WR_MAX_SPEED_HZ: u64 = iow(4, 4);

    let fd = file.as_raw_fd();
    let mode: u8 = 0;
    let bits: u8 = 8;
    let check = |r: libc::c_int| {
        if r < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    };
    // SAFETY: each request names the width of the value it points at, and `fd` is open.
    unsafe {
        check(libc::ioctl(fd, SPI_IOC_WR_MODE as _, &mode))?;
        check(libc::ioctl(fd, SPI_IOC_WR_BITS_PER_WORD as _, &bits))?;
        check(libc::ioctl(fd, SPI_IOC_WR_MAX_SPEED_HZ as _, &hz))?;
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn configure_spi(_: &File, _: u32) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "SPI rings are driven through Linux spidev",
    ))
}

/// A USB serial port (CDC ACM): the microcontroller ignores the baud rate, so none is set.
pub struct Serial {
    file: File,
}

impl Serial {
    pub fn open(device: &Path) -> io::Result<Self> {
        Ok(Self {
            file: OpenOptions::new().write(true).open(device)?,
        })
    }
}

impl Strip for Serial {
    fn write(&mut self, frame: &[Rgb]) -> io::Result<()> {
        self.file.write_all(&crate::wire::serial_line(frame))?;
        self.file.flush()
    }
}
