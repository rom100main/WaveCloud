//! macOS audio output, backed by `AVFoundation`.
use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
use objc2_core_media::CMTime;
use objc2_foundation::NSString;

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {}

pub struct Player {
    player: Retained<AnyObject>,
}
impl Player {
    pub fn new() -> Self {
        // The player is created and controlled on GPUI's main thread.
        let player = unsafe { msg_send![class!(AVPlayer), new] };
        Self { player }
    }
    pub fn play_url(&self, url: &str) -> Result<(), String> {
        unsafe {
            let string = NSString::from_str(url);
            let url: Option<Retained<AnyObject>> =
                msg_send![class!(NSURL), URLWithString: &*string];
            let url = url.ok_or("Invalid audio URL")?;
            let item: Retained<AnyObject> =
                msg_send![class!(AVPlayerItem), playerItemWithURL: &*url];
            let _: () = msg_send![&*self.player, replaceCurrentItemWithPlayerItem: &*item];
            let _: () = msg_send![&*self.player, play];
        }
        Ok(())
    }
    pub fn play(&self) {
        unsafe {
            let _: () = msg_send![&*self.player, play];
        }
    }
    pub fn pause(&self) {
        unsafe {
            let _: () = msg_send![&*self.player, pause];
        }
    }
    pub fn position(&self) -> f64 {
        unsafe {
            let time: CMTime = msg_send![&*self.player, currentTime];
            let seconds = time.seconds();
            if seconds.is_finite() {
                seconds.max(0.)
            } else {
                0.
            }
        }
    }
    pub fn set_volume(&self, volume: f32) {
        unsafe {
            let _: () = msg_send![&*self.player, setVolume: volume.clamp(0., 1.)];
        }
    }
    pub fn failed(&self) -> bool {
        unsafe {
            let item: Option<Retained<AnyObject>> = msg_send![&*self.player, currentItem];
            item.is_some_and(|item| {
                let status: isize = msg_send![&*item, status];
                status == 2
            })
        }
    }
    pub fn seek(&self, seconds: f64) {
        unsafe {
            let time = CMTime::with_seconds(seconds, 600);
            let _: () = msg_send![&*self.player, seekToTime: time];
        }
    }
}
impl Drop for Player {
    fn drop(&mut self) {
        self.pause();
    }
}
