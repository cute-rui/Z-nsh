//! Own the authorized Android USB descriptor on one worker. No USB device
//! enumeration, configuration changes or kernel-driver detachment.
use anyhow::{Context, Result, ensure};
use libusb1_sys::{constants::*, *};
use nx_camera::{
    live::{Frame, FrameSource},
    uvc::{Endpoint, Session, Stream, VideoFrame},
};
use std::{
    collections::VecDeque,
    os::fd::{AsRawFd, OwnedFd},
    ptr::{NonNull, null_mut},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const LOST: &str = "USB video disconnected. Reconnect and refresh.";

struct Device {
    context: *mut libusb_context,
    handle: *mut libusb_device_handle,
    interface: Option<i32>,
    // libusb_wrap_sys_device borrows the descriptor until libusb_close.
    _fd: OwnedFd,
}

impl Device {
    fn open(fd: OwnedFd) -> Result<Self> {
        static NO_DISCOVERY: OnceLock<i32> = OnceLock::new();
        // SAFETY: This is libusb's process default with no argument value.
        // Set it before the first init so an unprivileged Android process
        // never attempts to enumerate /dev/bus/usb.
        let status = NO_DISCOVERY.get_or_init(|| unsafe {
            libusb_set_option(null_mut(), LIBUSB_OPTION_NO_DEVICE_DISCOVERY)
        });
        ensure!(*status == 0, "USB video initialization failed");
        let mut device = Self {
            context: null_mut(),
            handle: null_mut(),
            interface: None,
            _fd: fd,
        };
        let mut context = null_mut();
        // SAFETY: valid writable output pointer. Keep it only on success.
        ensure!(
            unsafe { libusb_init(&mut context) } == 0,
            "USB video initialization failed"
        );
        device.context = context;
        let mut handle = null_mut();
        // libusb1-sys 0.7 spells the C intptr_t argument as *mut c_int.
        // Android/Linux pass the descriptor itself, never an address to a descriptor.
        let sys_device = std::ptr::without_provenance_mut(device._fd.as_raw_fd() as usize);
        // SAFETY: the owning descriptor remains open until after the handle closes.
        ensure!(
            unsafe { libusb_wrap_sys_device(device.context, sys_device, &mut handle) } == 0,
            LOST
        );
        device.handle = handle;
        Ok(device)
    }

    fn start(&mut self, descriptors: &[u8], edge: u32) -> Result<Session> {
        let mut configuration = 0;
        // SAFETY: only this thread accesses the initialized device. No async
        // transfers have been submitted when control requests are sent.
        unsafe {
            ensure!(
                libusb_get_configuration(self.handle, &mut configuration) == 0,
                LOST
            );
            let stream = Stream::choose(descriptors, configuration.try_into()?, edge)?;
            let face = i32::from(stream.interface);
            ensure!(
                libusb_claim_interface(self.handle, face) == 0,
                "USB video is busy. Close other camera apps."
            );
            self.interface = Some(face);
            let session = stream.negotiate(|kind, request, selector, buffer| {
                let count = libusb_control_transfer(
                    self.handle,
                    kind,
                    request,
                    selector,
                    u16::from(stream.interface),
                    buffer.as_mut_ptr(),
                    buffer.len().try_into()?,
                    500,
                );
                ensure!(count >= 0, "USB video negotiation failed");
                Ok(count as usize)
            })?;
            if session.endpoint.alternate != 0 {
                ensure!(
                    libusb_set_interface_alt_setting(
                        self.handle,
                        face,
                        i32::from(session.endpoint.alternate)
                    ) == 0,
                    "Insufficient USB bandwidth. Choose a smaller video mode."
                );
            }
            Ok(session)
        }
    }

    fn dispatch(&self) -> Result<()> {
        let timeout = libc::timeval {
            tv_sec: 0,
            tv_usec: 20_000,
        };
        // SAFETY: the event loop and all callbacks run on this worker.
        let status = unsafe { libusb_handle_events_timeout(self.context, &timeout) };
        ensure!(matches!(status, 0 | LIBUSB_ERROR_INTERRUPTED), LOST);
        Ok(())
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: transfers borrow this device so all of them have retired.
        unsafe {
            if let Some(number) = self.interface.take() {
                libusb_release_interface(self.handle, number);
            }
            if !self.handle.is_null() {
                libusb_close(self.handle)
            }
            if !self.context.is_null() {
                libusb_exit(self.context)
            }
        }
    }
}

// The callback only signals completion. All decoding, error handling and
// resubmission happen outside libusb, in the original submission order.
extern "system" fn completed(transfer: *mut libusb_transfer) {
    // SAFETY: user_data is a stable heap allocation owned by Slot, kept
    // until cancellation or completion has been dispatched.
    unsafe { (*(*transfer).user_data.cast::<AtomicBool>()).store(true, Ordering::Release) }
}

struct Slot<'a> {
    device: &'a Device,
    transfer: NonNull<libusb_transfer>,
    done: Box<AtomicBool>,
    buffer: Vec<u8>,
    packets: usize,
    stride: usize,
}

impl<'a> Slot<'a> {
    fn new(device: &'a Device, ep: Endpoint) -> Result<Self> {
        let packets = if ep.isochronous { 32 } else { 0 };
        let mut buffer = vec![0; ep.packet * packets.max(1)];
        let done = Box::new(AtomicBool::new(true));
        let user_data = std::ptr::from_ref(done.as_ref()).cast_mut().cast();
        // SAFETY: libusb owns its transfer including the flexible array of
        // exactly 'packets' descriptors. Both allocations outlive submission
        // and are never resized while held by libusb.
        unsafe {
            let transfer = NonNull::new(libusb_alloc_transfer(packets as i32))
                .context("USB video allocation failed")?;
            let t = transfer.as_ptr();
            if ep.isochronous {
                libusb_fill_iso_transfer(
                    t,
                    device.handle,
                    ep.address,
                    buffer.as_mut_ptr(),
                    buffer.len() as i32,
                    packets as i32,
                    completed,
                    user_data,
                    800,
                );
                libusb_set_iso_packet_lengths(t, ep.packet as u32);
            } else {
                libusb_fill_bulk_transfer(
                    t,
                    device.handle,
                    ep.address,
                    buffer.as_mut_ptr(),
                    buffer.len() as i32,
                    completed,
                    user_data,
                    800,
                );
            }
            Ok(Self {
                device,
                transfer,
                done,
                buffer,
                packets,
                stride: ep.packet,
            })
        }
    }

    fn submit(&mut self) -> Result<()> {
        ensure!(
            self.done.swap(false, Ordering::AcqRel),
            "USB transfer already active"
        );
        // SAFETY: a successful submission is retired before any further access.
        if unsafe { libusb_submit_transfer(self.transfer.as_ptr()) } != 0 {
            self.done.store(true, Ordering::Release);
            anyhow::bail!(LOST)
        }
        Ok(())
    }

    fn consume(&self, session: &mut Session, output: &Shared) -> Result<()> {
        ensure!(
            self.done.load(Ordering::Acquire),
            "USB transfer not complete"
        );
        // SAFETY: libusb returned this slot. No pending transfer can modify it.
        let t = unsafe { self.transfer.as_ref() };
        if t.status == LIBUSB_TRANSFER_TIMED_OUT {
            session.lost_packet();
            return Ok(());
        }
        ensure!(t.status == LIBUSB_TRANSFER_COMPLETED, LOST);
        if self.packets == 0 {
            let data = self
                .buffer
                .get(..usize::try_from(t.actual_length)?)
                .context(LOST)?;
            output.packet(session, data);
        } else {
            for i in 0..self.packets {
                // SAFETY: each isochronous descriptor belongs to the array
                // allocated with libusb_alloc_transfer(self.packets).
                let p = unsafe { &*t.iso_packet_desc.as_ptr().add(i) };
                if p.status != LIBUSB_TRANSFER_COMPLETED || p.actual_length as usize > self.stride {
                    session.lost_packet();
                    continue;
                }
                let start = self.stride * i;
                output.packet(
                    session,
                    &self.buffer[start..start + p.actual_length as usize],
                );
            }
        }
        Ok(())
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        if !self.done.load(Ordering::Acquire) {
            // SAFETY: cancellation is asynchronous, even after unplugging.
            // Never release a buffer until its callback has returned.
            unsafe {
                libusb_cancel_transfer(self.transfer.as_ptr());
            }
            while !self.done.load(Ordering::Acquire) {
                if self.device.dispatch().is_err() {
                    thread::sleep(Duration::from_millis(5))
                }
            }
        }
        // SAFETY: this allocation has no pending completion.
        unsafe { libusb_free_transfer(self.transfer.as_ptr()) }
    }
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    latest: Mutex<Option<VideoFrame>>,
}
impl Shared {
    fn packet(&self, session: &mut Session, payload: &[u8]) {
        if let Some(frame) = session.accept(payload) {
            *self.latest.lock().unwrap_or_else(|e| e.into_inner()) = Some(frame)
        }
    }
}

fn run(
    fd: OwnedFd,
    descriptors: &[u8],
    edge: u32,
    output: &Shared,
    mut allowed: impl FnMut() -> bool,
) -> Result<()> {
    ensure!(allowed(), LOST);
    let mut device = Device::open(fd)?;
    let mut session = device.start(descriptors, edge)?;
    ensure!(allowed() && !output.stop.load(Ordering::Acquire), LOST);
    let mut pending = VecDeque::new();
    let ep = session.endpoint;
    let bytes = ep.packet * if ep.isochronous { 32 } else { 1 };
    let count = ((8 << 20) / bytes).clamp(1, 6);
    for _ in 0..count {
        let mut slot = Slot::new(&device, ep)?;
        slot.submit()?;
        pending.push_back(slot);
    }
    let mut check = Instant::now();
    while !output.stop.load(Ordering::Acquire) {
        if check.elapsed() >= Duration::from_millis(100) {
            ensure!(allowed(), LOST);
            check = Instant::now();
        }
        device.dispatch()?;
        while pending
            .front()
            .is_some_and(|s| s.done.load(Ordering::Acquire))
        {
            let mut slot = pending.pop_front().unwrap();
            slot.consume(&mut session, output)?;
            slot.submit()?;
            pending.push_back(slot);
        }
    }
    Ok(())
}

pub(super) struct Direct {
    shared: Arc<Shared>,
    worker: Option<thread::JoinHandle<Result<()>>>,
}

impl Direct {
    pub fn start(
        fd: OwnedFd,
        descriptors: Vec<u8>,
        edge: u32,
        allowed: impl FnMut() -> bool + Send + 'static,
    ) -> Result<Self> {
        let shared = Arc::new(Shared::default());
        let output = shared.clone();
        let worker = thread::Builder::new()
            .name("usb-video".into())
            .spawn(move || run(fd, &descriptors, edge, &output, allowed))?;
        Ok(Self {
            shared,
            worker: Some(worker),
        })
    }
}

impl FrameSource for Direct {
    fn next_frame(&mut self) -> Result<Option<Frame>> {
        if self.worker.as_ref().is_some_and(|w| w.is_finished()) {
            self.worker
                .take()
                .unwrap()
                .join()
                .map_err(|_| anyhow::anyhow!(LOST))??;
            anyhow::bail!(LOST)
        }
        let latest = self
            .shared
            .latest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        latest.map(VideoFrame::into_frame).transpose()
    }
}

impl Drop for Direct {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    #[test]
    fn libusb_slot_layout_and_grant_revocation() -> Result<()> {
        // Allocate transfers with the linked library. Never submit to a device.
        let stub = Device {
            context: null_mut(),
            handle: null_mut(),
            interface: None,
            _fd: File::open("/dev/null")?.into(),
        };
        for isochronous in [true, false] {
            let ep = Endpoint {
                address: 0x83,
                alternate: 1,
                isochronous,
                packet: 1024,
            };
            let mut slot = Slot::new(&stub, ep)?;
            let pointer = slot.transfer.as_ptr();
            // SAFETY: no submission is outstanding. Invoke the callback with
            // precisely the pointer and user_data registered for this slot.
            unsafe {
                assert_eq!((*pointer).length as usize, slot.buffer.len());
                assert_eq!((*pointer).buffer, slot.buffer.as_mut_ptr());
                if isochronous {
                    assert_eq!((*pointer).num_iso_packets, 32);
                    assert_eq!((*(*pointer).iso_packet_desc.as_ptr().add(31)).length, 1024);
                }
                slot.done.store(false, Ordering::Release);
                ((*pointer).callback)(pointer);
            }
            assert!(slot.done.load(Ordering::Acquire));
        }
        let mut source = Direct::start(File::open("/dev/null")?.into(), vec![], 1280, || false)?;
        let began = Instant::now();
        while source.next_frame().is_ok() {
            ensure!(
                began.elapsed() < Duration::from_secs(2),
                "Capture survived permission removal"
            );
            thread::sleep(Duration::from_millis(5))
        }
        Ok(())
    }
}
