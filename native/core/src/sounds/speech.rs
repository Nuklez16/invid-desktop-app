//! Windows returns a WAV stream. The existing cue worker decodes and plays it
//! on the selected output device, respecting volume and quiet settings.
use windows::{
    Media::SpeechSynthesis::SpeechSynthesizer, Storage::Streams::DataReader, core::HSTRING,
};

pub(super) fn wav(phrase: &str) -> Option<Vec<u8>> {
    let synth = SpeechSynthesizer::new().ok()?;
    let stream = synth
        .SynthesizeTextToStreamAsync(&HSTRING::from(phrase))
        .ok()?
        .join()
        .ok()?;
    let size = u32::try_from(stream.Size().ok()?).ok()?;
    if !(1..=4 * 1024 * 1024).contains(&size) {
        return None;
    }
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).ok()?).ok()?;
    if reader.LoadAsync(size).ok()?.join().ok()? != size {
        return None;
    }
    let mut data = vec![0; size as usize];
    reader.ReadBytes(&mut data).ok()?;
    Some(data)
}
