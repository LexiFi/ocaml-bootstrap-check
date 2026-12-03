//! Channels: a port of runtime/io.c, buffers and all, so that what is
//! written reaches the files when it does with OCaml's runtime (stdout and
//! stderr interleave in the same way).
//!
//! File descriptors are numbers, as in C: indices in a table of files,
//! where 0, 1 and 2 are copies (dup) of the process's own. A channel is a
//! custom block holding the number of the channel in the runtime.

use std::fs::File;
use std::io::{self, IsTerminal, Read, Seek, SeekFrom, Write};
use std::os::fd::AsFd;

use crate::runtime::custom::CustomOps;
use crate::runtime::fail::{Fail, Res, failwith, strerror};
use crate::runtime::intern::{self, Reader};
use crate::runtime::r#extern::{self, Flags};
use crate::runtime::{Prim, Runtime};
use crate::runtime::mlvalues::Value;

/// IO_BUFFER_SIZE
pub const IO_BUFFER_SIZE: usize = 65536;

const EBADF: i32 = 9;

/// A channel (struct channel). The buffer is `buff`, from 0 to `end`;
/// an in channel has its data from `curr` to `max`, an out channel from 0
/// to `curr`.
pub struct Channel {
    /// -1 once closed
    pub fd: i64,
    /// The position in the file of the end of the buffer (in) or of its
    /// start (out); -1 if the file cannot seek
    pub offset: i64,
    buff: Vec<u8>,
    curr: usize,
    max: usize,
    end: usize,
    /// An open out channel (max == NULL in the C)
    out: bool,
    unbuffered: bool,
    pub name: Option<Vec<u8>>,
}

pub struct Io {
    fds: Vec<Option<File>>,
    channels: Vec<Channel>,
}

impl Default for Io {
    fn default() -> Self {
        Self::new()
    }
}

/// caml_sys_io_error(NO_ARG)
fn io_error<T>(err: io::Error) -> Res<T> {
    if err.kind() == io::ErrorKind::WouldBlock { Err(Fail::SysBlockedIo) } else { Err(Fail::SysError(strerror(&err))) }
}

impl Io {
    pub fn new() -> Io {
        let dup = |fd: std::os::fd::BorrowedFd| fd.try_clone_to_owned().ok().map(File::from);
        let fds = vec![dup(io::stdin().as_fd()), dup(io::stdout().as_fd()), dup(io::stderr().as_fd())];
        Io { fds, channels: Vec::new() }
    }

    // -- File descriptors ----------------------------------------------------

    /// A new descriptor for this file: the smallest free one, as open(2).
    pub fn add_fd(&mut self, f: File) -> i64 {
        match self.fds.iter().position(Option::is_none) {
            Some(i) => {
                self.fds[i] = Some(f);
                i as i64
            }
            None => {
                self.fds.push(Some(f));
                self.fds.len() as i64 - 1
            }
        }
    }

    pub fn file(&mut self, fd: i64) -> io::Result<&mut File> {
        usize::try_from(fd)
            .ok()
            .and_then(|i| self.fds.get_mut(i))
            .and_then(Option::as_mut)
            .ok_or(io::Error::from_raw_os_error(EBADF))
    }

    /// close(2)
    pub fn close_fd(&mut self, fd: i64) -> io::Result<()> {
        self.file(fd)?;
        self.fds[fd as usize] = None;
        Ok(())
    }

    pub fn isatty(&mut self, fd: i64) -> bool {
        self.file(fd).is_ok_and(|f| f.is_terminal())
    }

    /// read(2), retried if interrupted.
    fn read_fd(&mut self, fd: i64, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            match self.file(fd)?.read(buf) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                r => return r,
            }
        }
    }

    fn write_fd(&mut self, fd: i64, buf: &[u8]) -> io::Result<usize> {
        self.file(fd)?.write(buf)
    }

    fn lseek(&mut self, fd: i64, pos: SeekFrom) -> io::Result<i64> {
        Ok(self.file(fd)?.seek(pos)? as i64)
    }

    // -- Channels ------------------------------------------------------------

    pub fn channel(&mut self, ch: usize) -> &mut Channel {
        &mut self.channels[ch]
    }

    /// caml_open_descriptor_in
    pub fn open_descriptor_in(&mut self, fd: i64) -> usize {
        let offset = self.lseek(fd, SeekFrom::Current(0)).unwrap_or(-1);
        self.channels.push(Channel {
            fd,
            offset,
            buff: vec![0; IO_BUFFER_SIZE],
            curr: 0,
            max: 0,
            end: IO_BUFFER_SIZE,
            out: false,
            unbuffered: false,
            name: None,
        });
        self.channels.len() - 1
    }

    pub fn open_descriptor_out(&mut self, fd: i64) -> usize {
        let ch = self.open_descriptor_in(fd);
        self.channels[ch].out = true;
        ch
    }

    /// caml_ml_out_channels_list: the open out channels, the most recently
    /// opened first.
    pub fn out_channels(&self) -> Vec<usize> {
        (0..self.channels.len()).rev().filter(|&ch| self.channels[ch].out).collect()
    }

    /// caml_ml_close_channel
    pub fn close_channel(&mut self, ch: usize) -> Res<()> {
        let c = &mut self.channels[ch];
        if c.fd == -1 {
            return Ok(());
        }
        let fd = c.fd;
        c.fd = -1;
        // A buffer of one byte, full (out) or empty (in): every read or
        // write goes to the file, and fails
        c.buff = vec![0];
        c.end = 1;
        if c.out {
            c.out = false;
            c.curr = 1;
            c.max = 1;
        } else {
            c.curr = 0;
            c.max = 0;
        }
        match self.close_fd(fd) {
            Ok(()) => Ok(()),
            Err(e) => Err(Fail::SysError(strerror(&e))),
        }
    }

    /// caml_channel_size
    pub fn channel_size(&mut self, ch: usize) -> Res<i64> {
        let (fd, offset) = (self.channels[ch].fd, self.channels[ch].offset);
        let r = (|| {
            let end = self.lseek(fd, SeekFrom::End(0))?;
            if self.lseek(fd, SeekFrom::Start(offset as u64))? != offset {
                return Err(io::Error::from_raw_os_error(22));
            }
            Ok(end)
        })();
        r.map_err(|e| Fail::SysError(strerror(&e)))
    }

    // -- Output --------------------------------------------------------------

    /// flush_partial: writes what it can of the buffer; whether it is empty
    /// then.
    fn flush_partial(&mut self, ch: usize, exn_if_closed: bool) -> Res<bool> {
        let fd = self.channels[ch].fd;
        if fd == -1 {
            return if exn_if_closed { io_error(io::Error::from_raw_os_error(EBADF)) } else { Ok(true) };
        }
        let towrite = self.channels[ch].curr;
        if towrite > 0 {
            let r = loop {
                let buf = std::mem::take(&mut self.channels[ch].buff);
                let r = self.write_fd(fd, &buf[..towrite]);
                self.channels[ch].buff = buf;
                match r {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    r => break r,
                }
            };
            let c = &mut self.channels[ch];
            let written = match r {
                Ok(n) => n,
                Err(e) => {
                    // A permanent failure: discard the data, so that a
                    // close succeeds
                    if matches!(e.raw_os_error(), Some(9 | 32 | 104)) {
                        c.curr = 0;
                    }
                    return io_error(e);
                }
            };
            c.offset += written as i64;
            c.buff.copy_within(written..towrite, 0);
            c.curr -= written;
        }
        Ok(self.channels[ch].curr == 0)
    }

    /// caml_flush
    pub fn flush(&mut self, ch: usize) -> Res<()> {
        while !self.flush_partial(ch, true)? {}
        Ok(())
    }

    /// caml_ml_flush: nothing on a closed channel.
    pub fn ml_flush(&mut self, ch: usize) -> Res<()> {
        while !self.flush_partial(ch, false)? {}
        Ok(())
    }

    pub fn flush_if_unbuffered(&mut self, ch: usize) -> Res<()> {
        if self.channels[ch].unbuffered { self.flush(ch) } else { Ok(()) }
    }

    pub fn set_buffered(&mut self, ch: usize, buffered: bool) -> Res<()> {
        self.channels[ch].unbuffered = !buffered;
        if !buffered && self.channels[ch].fd != -1 { self.flush(ch) } else { Ok(()) }
    }

    pub fn is_buffered(&self, ch: usize) -> bool {
        !self.channels[ch].unbuffered
    }

    /// Putch
    pub fn putch(&mut self, ch: usize, b: u8) -> Res<()> {
        if self.channels[ch].curr >= self.channels[ch].end {
            self.flush_partial(ch, true)?;
        }
        let c = &mut self.channels[ch];
        c.buff[c.curr] = b;
        c.curr += 1;
        Ok(())
    }

    /// caml_putblock: writes some of p, says how much.
    pub fn putblock(&mut self, ch: usize, p: &[u8]) -> Res<usize> {
        let c = &mut self.channels[ch];
        let n = p.len().min(i32::MAX as usize);
        let free = c.end - c.curr;
        if n < free {
            c.buff[c.curr..c.curr + n].copy_from_slice(&p[..n]);
            c.curr += n;
            Ok(n)
        } else {
            c.buff[c.curr..c.end].copy_from_slice(&p[..free]);
            c.curr = c.end;
            self.flush_partial(ch, true)?;
            Ok(free)
        }
    }

    pub fn really_putblock(&mut self, ch: usize, mut p: &[u8]) -> Res<()> {
        while !p.is_empty() {
            let n = self.putblock(ch, p)?;
            p = &p[n..];
        }
        Ok(())
    }

    /// caml_seek_out
    pub fn seek_out(&mut self, ch: usize, dest: i64) -> Res<()> {
        self.flush(ch)?;
        let fd = self.channels[ch].fd;
        match self.lseek(fd, SeekFrom::Start(dest as u64)) {
            Ok(res) if res == dest => {}
            Ok(_) => return Err(Fail::SysError(strerror(&io::Error::from_raw_os_error(22)))),
            Err(e) => return Err(Fail::SysError(strerror(&e))),
        }
        self.channels[ch].offset = dest;
        Ok(())
    }

    pub fn pos_out(&self, ch: usize) -> i64 {
        let c = &self.channels[ch];
        c.offset + c.curr as i64
    }

    // -- Input ---------------------------------------------------------------

    /// Reads into the buffer from `from`, at most to its end.
    fn read_into_buffer(&mut self, ch: usize, from: usize) -> Res<usize> {
        let fd = self.channels[ch].fd;
        let end = self.channels[ch].end;
        let mut buf = std::mem::take(&mut self.channels[ch].buff);
        let r = self.read_fd(fd, &mut buf[from..end]);
        self.channels[ch].buff = buf;
        match r {
            Ok(n) => Ok(n),
            Err(e) => io_error(e),
        }
    }

    /// caml_refill: End_of_file at the end.
    fn refill(&mut self, ch: usize) -> Res<u8> {
        let n = self.read_into_buffer(ch, 0)?;
        if n == 0 {
            return Err(Fail::EndOfFile);
        }
        let c = &mut self.channels[ch];
        c.offset += n as i64;
        c.max = n;
        c.curr = 1;
        Ok(c.buff[0])
    }

    /// Getch
    pub fn getch(&mut self, ch: usize) -> Res<u8> {
        let c = &mut self.channels[ch];
        if c.curr >= c.max {
            self.refill(ch)
        } else {
            c.curr += 1;
            Ok(c.buff[c.curr - 1])
        }
    }

    /// caml_getword: a 32-bit big-endian integer.
    pub fn getword(&mut self, ch: usize) -> Res<u32> {
        let mut res = 0u32;
        for _ in 0..4 {
            res = (res << 8) + self.getch(ch)? as u32;
        }
        Ok(res)
    }

    /// caml_getblock: reads some of p (0 at the end of the file).
    pub fn getblock(&mut self, ch: usize, p: &mut [u8]) -> Res<usize> {
        let n = p.len().min(i32::MAX as usize);
        let c = &mut self.channels[ch];
        let avail = c.max - c.curr;
        if n <= avail {
            p[..n].copy_from_slice(&c.buff[c.curr..c.curr + n]);
            c.curr += n;
            Ok(n)
        } else if avail > 0 {
            p[..avail].copy_from_slice(&c.buff[c.curr..c.max]);
            c.curr += avail;
            Ok(avail)
        } else {
            let nread = self.read_into_buffer(ch, 0)?;
            let c = &mut self.channels[ch];
            c.offset += nread as i64;
            c.max = nread;
            let n = n.min(nread);
            p[..n].copy_from_slice(&c.buff[..n]);
            c.curr = n;
            Ok(n)
        }
    }

    /// caml_really_getblock: as much of p as the file has, how much.
    pub fn really_getblock(&mut self, ch: usize, p: &mut [u8]) -> Res<usize> {
        let mut k = 0;
        while k < p.len() {
            let r = self.getblock(ch, &mut p[k..])?;
            if r == 0 {
                break;
            }
            k += r;
        }
        Ok(k)
    }

    /// caml_seek_in: within the buffer if it can.
    pub fn seek_in(&mut self, ch: usize, dest: i64) -> Res<()> {
        let c = &mut self.channels[ch];
        if dest >= c.offset - c.max as i64 && dest <= c.offset {
            c.curr = c.max - (c.offset - dest) as usize;
            return Ok(());
        }
        let fd = c.fd;
        match self.lseek(fd, SeekFrom::Start(dest as u64)) {
            Ok(res) if res == dest => {}
            Ok(_) => return Err(Fail::SysError(strerror(&io::Error::from_raw_os_error(22)))),
            Err(e) => return Err(Fail::SysError(strerror(&e))),
        }
        let c = &mut self.channels[ch];
        c.offset = dest;
        c.curr = 0;
        c.max = 0;
        Ok(())
    }

    pub fn pos_in(&self, ch: usize) -> i64 {
        let c = &self.channels[ch];
        c.offset - (c.max - c.curr) as i64
    }

    /// caml_input_scan_line: the length of the next line, newline
    /// included; minus the length of what is there if there is no newline
    /// (at the end of the file, or the buffer is full).
    pub fn input_scan_line(&mut self, ch: usize) -> Res<i64> {
        let mut p = self.channels[ch].curr;
        loop {
            if p >= self.channels[ch].max {
                let c = &mut self.channels[ch];
                // Make room: shift the unread data to the start
                if c.curr > 0 {
                    c.buff.copy_within(c.curr..c.max, 0);
                    let n = c.curr;
                    c.curr -= n;
                    c.max -= n;
                    p -= n;
                }
                if c.max >= c.end {
                    return Ok(-((c.max - c.curr) as i64));
                }
                let max = c.max;
                let n = self.read_into_buffer(ch, max)?;
                let c = &mut self.channels[ch];
                if n == 0 {
                    return Ok(-((c.max - c.curr) as i64));
                }
                c.offset += n as i64;
                c.max += n;
            }
            let c = &self.channels[ch];
            p += 1;
            if c.buff[p - 1] == b'\n' {
                return Ok((p - c.curr) as i64);
            }
        }
    }
}

// -- Primitives -------------------------------------------------------------------------

fn int(v: Value) -> i64 {
    v.int()
}

/// The channel of a channel value.
pub fn chan(rt: &Runtime, v: Value) -> usize {
    debug_assert_eq!(rt.heap.custom_ops(v), CustomOps::Channel);
    rt.heap.raw_field(v, 1) as usize
}

/// caml_alloc_channel
pub fn alloc_channel(rt: &mut Runtime, ch: usize) -> Value {
    let v = rt.heap.alloc_custom(CustomOps::Channel, 8);
    rt.heap.set_raw_field(v, 1, ch as u64);
    v
}

fn unit(r: Res<()>) -> Res<Value> {
    r.map(|()| Value::UNIT)
}

/// A file offset that must fit in an OCaml int (EOVERFLOW otherwise).
fn offset_value(pos: i64) -> Res<Value> {
    if pos > i64::MAX >> 1 {
        return Err(Fail::SysError(strerror(&io::Error::from_raw_os_error(75))));
    }
    Ok(Value::of_int(pos))
}

/// caml_ml_output_bytes(chan, buff, start, length)
fn output_bytes(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let ch = chan(rt, a[0]);
    let (mut pos, mut len) = (int(a[2]) as usize, int(a[3]) as usize);
    while len > 0 {
        let written = rt.io.putblock(ch, &rt.heap.bytes(a[1])[pos..pos + len])?;
        pos += written;
        len -= written;
    }
    unit(rt.io.flush_if_unbuffered(ch))
}

/// caml_ml_input(chan, buff, start, length): what getblock gives.
fn input(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let ch = chan(rt, a[0]);
    let (start, len) = (int(a[2]) as usize, int(a[3]) as usize);
    let n = rt.io.getblock(ch, &mut rt.heap.bytes_mut(a[1])[start..start + len])?;
    Ok(Value::of_int(n as i64))
}

/// caml_input_val: a marshalled value from the channel.
fn input_value(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let ch = chan(rt, a[0]);
    let mut header = [0u8; 32];
    let r = rt.io.really_getblock(ch, &mut header[..5])?;
    if r == 0 {
        return Err(Fail::EndOfFile);
    } else if r < 5 {
        return failwith("input_value: truncated object");
    }
    let hlen = match u32::from_be_bytes(header[..4].try_into().unwrap()) {
        r#extern::INTEXT_MAGIC_NUMBER_BIG => 32,
        r#extern::INTEXT_MAGIC_NUMBER_COMPRESSED => (header[4] & 0x3F) as usize,
        _ => 20,
    };
    if hlen <= 5 || rt.io.really_getblock(ch, &mut header[5..hlen])? < hlen - 5 {
        return failwith("input_value: truncated object");
    }
    let h = intern::parse_header(&mut Reader::new(&header[..hlen]), "input_value")?;
    let mut data = vec![0; h.data_len as usize];
    if rt.io.really_getblock(ch, &mut data)? < data.len() {
        return failwith("input_value: truncated object");
    }
    intern::intern(&mut rt.heap, &data, &h, "input_value")
}

/// caml_output_value(chan, v, flags)
fn output_value(rt: &mut Runtime, a: &[Value]) -> Res<Value> {
    let ch = chan(rt, a[0]);
    let flags = Flags::of_list(&rt.heap, a[2]);
    let (header, data) = r#extern::extern_value(&rt.heap, a[1], flags)?;
    rt.io.really_putblock(ch, &header)?;
    rt.io.really_putblock(ch, &data)?;
    unit(rt.io.flush_if_unbuffered(ch))
}

pub const PRIMITIVES: &[(&str, Prim)] = &[
    ("caml_ml_open_descriptor_in", |rt, a| {
        let ch = rt.io.open_descriptor_in(int(a[0]));
        Ok(alloc_channel(rt, ch))
    }),
    ("caml_ml_open_descriptor_out", |rt, a| {
        let ch = rt.io.open_descriptor_out(int(a[0]));
        Ok(alloc_channel(rt, ch))
    }),
    // (the flags say whether the descriptor is a socket: only Windows
    // cares)
    ("caml_ml_open_descriptor_in_with_flags", |rt, a| {
        let ch = rt.io.open_descriptor_in(int(a[0]));
        Ok(alloc_channel(rt, ch))
    }),
    ("caml_ml_open_descriptor_out_with_flags", |rt, a| {
        let ch = rt.io.open_descriptor_out(int(a[0]));
        Ok(alloc_channel(rt, ch))
    }),
    ("caml_ml_set_channel_name", |rt, a| {
        let ch = chan(rt, a[0]);
        let name = rt.bytes_of(a[1]);
        rt.io.channel(ch).name = if name.is_empty() { None } else { Some(name) };
        Ok(Value::UNIT)
    }),
    ("caml_ml_out_channels_list", |rt, _| {
        let chans: Vec<Value> = rt.io.out_channels().into_iter().map(|ch| alloc_channel(rt, ch)).collect();
        Ok(rt.list(&chans))
    }),
    ("caml_channel_descriptor", |rt, a| {
        let ch = chan(rt, a[0]);
        match rt.io.channel(ch).fd {
            -1 => Err(Fail::SysError(strerror(&io::Error::from_raw_os_error(EBADF)))),
            fd => Ok(Value::of_int(fd)),
        }
    }),
    ("caml_ml_close_channel", |rt, a| {
        let ch = chan(rt, a[0]);
        unit(rt.io.close_channel(ch))
    }),
    ("caml_ml_channel_size", |rt, a| {
        let ch = chan(rt, a[0]);
        offset_value(rt.io.channel_size(ch)?)
    }),
    ("caml_ml_channel_size_64", |rt, a| {
        let ch = chan(rt, a[0]);
        let size = rt.io.channel_size(ch)?;
        Ok(rt.heap.copy_int64(size))
    }),
    // (binary and text modes are the same on Unix)
    ("caml_ml_set_binary_mode", |_, _| Ok(Value::UNIT)),
    ("caml_ml_is_binary_mode", |_, _| Ok(Value::TRUE)),
    ("caml_ml_flush", |rt, a| {
        let ch = chan(rt, a[0]);
        unit(rt.io.ml_flush(ch))
    }),
    ("caml_ml_set_buffered", |rt, a| {
        let ch = chan(rt, a[0]);
        unit(rt.io.set_buffered(ch, a[1] != Value::FALSE))
    }),
    ("caml_ml_is_buffered", |rt, a| {
        let ch = chan(rt, a[0]);
        Ok(Value::of_bool(rt.io.is_buffered(ch)))
    }),
    ("caml_ml_output_char", |rt, a| {
        let ch = chan(rt, a[0]);
        rt.io.putch(ch, int(a[1]) as u8)?;
        unit(rt.io.flush_if_unbuffered(ch))
    }),
    ("caml_ml_output_int", |rt, a| {
        let ch = chan(rt, a[0]);
        for b in (int(a[1]) as u32).to_be_bytes() {
            rt.io.putch(ch, b)?;
        }
        unit(rt.io.flush_if_unbuffered(ch))
    }),
    ("caml_ml_output_bytes", output_bytes),
    ("caml_ml_output", output_bytes),
    ("caml_ml_seek_out", |rt, a| {
        let ch = chan(rt, a[0]);
        unit(rt.io.seek_out(ch, int(a[1])))
    }),
    ("caml_ml_seek_out_64", |rt, a| {
        let ch = chan(rt, a[0]);
        let pos = rt.heap.int64_val(a[1]);
        unit(rt.io.seek_out(ch, pos))
    }),
    ("caml_ml_pos_out", |rt, a| {
        let ch = chan(rt, a[0]);
        offset_value(rt.io.pos_out(ch))
    }),
    ("caml_ml_pos_out_64", |rt, a| {
        let ch = chan(rt, a[0]);
        let pos = rt.io.pos_out(ch);
        Ok(rt.heap.copy_int64(pos))
    }),
    ("caml_ml_input_char", |rt, a| {
        let ch = chan(rt, a[0]);
        Ok(Value::of_int(rt.io.getch(ch)? as i64))
    }),
    ("caml_ml_input_int", |rt, a| {
        let ch = chan(rt, a[0]);
        // (sign-extended from 32 bits)
        Ok(Value::of_int(rt.io.getword(ch)? as i32 as i64))
    }),
    ("caml_ml_input", input),
    // (vchan, vbuf, vpos, vlen): bytes from and to a bigarray of bytes
    ("caml_ml_input_bigarray", |rt, a| {
        let ch = chan(rt, a[0]);
        let (pos, len) = (int(a[2]) as usize, int(a[3]) as usize);
        let buf = &mut crate::runtime::bigarray::data_mut(&mut rt.heap, a[1])[pos..pos + len];
        Ok(Value::of_int(rt.io.getblock(ch, buf)? as i64))
    }),
    ("caml_ml_output_bigarray", |rt, a| {
        let ch = chan(rt, a[0]);
        let (pos, len) = (int(a[2]) as usize, int(a[3]) as usize);
        let buf = &crate::runtime::bigarray::data(&rt.heap, a[1])[pos..pos + len];
        rt.io.really_putblock(ch, buf)?;
        Ok(Value::UNIT)
    }),
    ("caml_ml_seek_in", |rt, a| {
        let ch = chan(rt, a[0]);
        unit(rt.io.seek_in(ch, int(a[1])))
    }),
    ("caml_ml_seek_in_64", |rt, a| {
        let ch = chan(rt, a[0]);
        let pos = rt.heap.int64_val(a[1]);
        unit(rt.io.seek_in(ch, pos))
    }),
    ("caml_ml_pos_in", |rt, a| {
        let ch = chan(rt, a[0]);
        offset_value(rt.io.pos_in(ch))
    }),
    ("caml_ml_pos_in_64", |rt, a| {
        let ch = chan(rt, a[0]);
        let pos = rt.io.pos_in(ch);
        Ok(rt.heap.copy_int64(pos))
    }),
    ("caml_ml_input_scan_line", |rt, a| {
        let ch = chan(rt, a[0]);
        Ok(Value::of_int(rt.io.input_scan_line(ch)?))
    }),
    // (the number of rows of the terminal: it would take an ioctl; as when
    // it is unknown)
    ("caml_terminfo_rows", |_, _| Ok(Value::of_int(-1))),
    ("caml_input_value", input_value),
    ("caml_input_value_to_outside_heap", input_value),
    ("caml_output_value", output_value),
];
