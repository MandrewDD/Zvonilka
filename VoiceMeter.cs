using System;

namespace Zvonilka;

// One audio writer per participant. The UI reads levels only, never the PCM buffer.
internal sealed class VoiceMeter
{
    private const int HangoverMs = 240;
    private readonly Band[] bands = { new(140), new(370), new(960), new(2450), new(6200) };
    internal int Count => bands.Length;
    private volatile int lastVoice = Environment.TickCount - 1000;
    private volatile int lastLoud = Environment.TickCount - 1000;
    private int loudFrames;

    internal bool Active(int now) => unchecked((uint)(now - lastVoice)) < HangoverMs;
    internal bool Loud(int now) => unchecked((uint)(now - lastLoud)) < 220;

    internal double Height(int index, int now)
    {
        // DTX may stop sending frames altogether. Fade the last reading anyway.
        int age = Math.Max(0, unchecked(now - lastVoice));
        return 3 + bands[index].Level * Math.Min(1, Math.Max(0, HangoverMs - age) / 180.0);
    }

    internal void Update(short[] pcm, int now, bool inputClipped = false)
    {
        long energy = 0;
        int peak = 0;
        foreach (int sample in pcm)
        {
            energy += (long)sample * sample;
            peak = Math.Max(peak, Math.Abs(sample));
        }
        if (energy <= 180L * 180 * pcm.Length)
        {
            loudFrames = 0;
            return;
        }
        bool restart = !Active(now);
        if (restart) loudFrames = 0;
        // Flag a peak near full scale (-1 dBFS), or 60 ms of high RMS (-9 dBFS).
        loudFrames = energy >= 11627L * 11627 * pcm.Length ? Math.Min(3, loudFrames + 1) : 0;
        if (inputClipped || peak >= 29205 || loudFrames == 3) lastLoud = now;
        foreach (var band in bands) band.Measure(pcm, restart);
        lastVoice = now;
    }

    private sealed class Band
    {
        // Constant peak-gain band-pass biquad, Q = 1. Filter state stays on the audio thread.
        private readonly double b, a1, a2;
        private double z1, z2;
        internal volatile float Level;

        internal Band(int hz)
        {
            double w = 2 * Math.PI * hz / Voice.Rate;
            double alpha = Math.Sin(w) / 2;
            b = alpha / (1 + alpha);
            a1 = -2 * Math.Cos(w) / (1 + alpha);
            a2 = (1 - alpha) / (1 + alpha);
        }

        internal void Measure(short[] pcm, bool restart)
        {
            if (restart) z1 = z2 = 0;
            double energy = 0;
            foreach (int sample in pcm)
            {
                double input = b * sample;
                double y = input + z1;
                z1 = z2 - a1 * y;
                z2 = -input - a2 * y;
                energy += y * y;
            }
            // Immediate attack and gradual release. Log scale keeps quiet speech visible.
            double level = 4.5 * Math.Log10(1 + energy / (pcm.Length * 10000.0));
            Level = (float)Math.Min(20, Math.Max(level, restart ? 0 : Level * .82));
        }
    }
}
