//! What Direct3D's debug layers have to say.

use windows::core::Result;
use windows::Win32::Graphics::Direct3D11::{ID3D11InfoQueue, D3D11_MESSAGE, D3D11_MESSAGE_SEVERITY_WARNING};
use windows::Win32::Graphics::Direct3D12::{
    ID3D12InfoQueue, D3D12_MESSAGE, D3D12_MESSAGE_ID, D3D12_MESSAGE_ID_CLEARDEPTHSTENCILVIEW_MISMATCHINGCLEARVALUE,
    D3D12_MESSAGE_ID_CLEARRENDERTARGETVIEW_MISMATCHINGCLEARVALUE, D3D12_MESSAGE_SEVERITY_WARNING,
};

/// Hints that clearing would be faster in the colour a texture was made for.
/// The test programs clear textures of their own in many colours.
const ABOUT_SPEED: [D3D12_MESSAGE_ID; 2] =
    [D3D12_MESSAGE_ID_CLEARRENDERTARGETVIEW_MISMATCHINGCLEARVALUE, D3D12_MESSAGE_ID_CLEARDEPTHSTENCILVIEW_MISMATCHINGCLEARVALUE];

/// Fetch one message.  `get` fills in the size, and the message when there
/// is a place for it.
fn fetch<T>(get: impl Fn(Option<*mut T>, *mut usize) -> Result<()>) -> Option<Vec<u64>> {
    let mut size = 0;
    // Only asks for the size, which counts as an error for some versions.
    let _ = get(None, &mut size);
    let mut buffer = vec![0u64; size.div_ceil(8)];
    get(Some(buffer.as_mut_ptr().cast()), &mut size).ok()?;
    Some(buffer)
}

fn text(description: *const u8, length: usize) -> String {
    String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(description, length.saturating_sub(1)) }).into_owned()
}

/// Every warning and error since the last call.
pub fn of_direct3d11(queue: &ID3D11InfoQueue) -> Vec<String> {
    let mut found = Vec::new();
    unsafe {
        for i in 0..queue.GetNumStoredMessages() {
            let Some(buffer) = fetch::<D3D11_MESSAGE>(|to, size| queue.GetMessage(i, to, size)) else { continue };
            let message = &*buffer.as_ptr().cast::<D3D11_MESSAGE>();
            if message.Severity.0 <= D3D11_MESSAGE_SEVERITY_WARNING.0 {
                found.push(format!("{}: {}", message.ID.0, text(message.pDescription, message.DescriptionByteLength)));
            }
        }
        queue.ClearStoredMessages();
    }
    found
}

/// Every warning and error since the last call.
pub fn of_direct3d12(queue: &ID3D12InfoQueue) -> Vec<String> {
    let mut found = Vec::new();
    unsafe {
        for i in 0..queue.GetNumStoredMessages() {
            let Some(buffer) = fetch::<D3D12_MESSAGE>(|to, size| queue.GetMessage(i, to, size)) else { continue };
            let message = &*buffer.as_ptr().cast::<D3D12_MESSAGE>();
            if message.Severity.0 <= D3D12_MESSAGE_SEVERITY_WARNING.0 && !ABOUT_SPEED.contains(&message.ID) {
                found.push(format!("{}: {}", message.ID.0, text(message.pDescription, message.DescriptionByteLength)));
            }
        }
        queue.ClearStoredMessages();
    }
    found
}
