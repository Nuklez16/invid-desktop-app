/** A level as decibels below full scale, as the sensitivity setting is given. */
export const decibels = (rms: number) => (rms > 0.00001 ? 20 * Math.log10(rms) : -100);

/** The level of the samples an analyser holds right now. */
export function rmsOf(analyser: AnalyserNode, samples: Float32Array<ArrayBuffer>): number {
  analyser.getFloatTimeDomainData(samples);
  let sum = 0;
  for (const sample of samples) sum += sample * sample;
  return Math.sqrt(sum / samples.length);
}
