using System;
using System.Runtime.InteropServices;

namespace Zvonilka;

// One processor per local microphone. RNNoise expects floats in signed 16-bit PCM units.
internal sealed class MicrophoneProcessor : IDisposable
{
    private const int Block = 480; // 10 ms at 48 kHz
    private const double SpeechRms = 3900; // about -18.5 dBFS
    private const double MaxGain = 12;     // +21.6 dB
    internal const int PeakLimit = 28800;
    private readonly float[] buffer = new float[Block];
    private IntPtr state;
    private double power, gain = 1;
    private int hold;

    [DllImport("zvrn.dll", CallingConvention = CallingConvention.Cdecl)]
    private static extern IntPtr rnnoise_create(IntPtr model);

    [DllImport("zvrn.dll", CallingConvention = CallingConvention.Cdecl)]
    private static extern int rnnoise_init(IntPtr state, IntPtr model);

    [DllImport("zvrn.dll", CallingConvention = CallingConvention.Cdecl)]
    private static extern float rnnoise_process_frame(IntPtr state, [Out] float[] output, [In] float[] input);

    [DllImport("zvrn.dll", CallingConvention = CallingConvention.Cdecl)]
    private static extern void rnnoise_destroy(IntPtr state);

    public MicrophoneProcessor()
    {
        state = rnnoise_create(IntPtr.Zero);
        if (state == IntPtr.Zero) throw new InvalidOperationException("Не удалось запустить шумоподавление.");
    }

    public void Reset()
    {
        if (rnnoise_init(state, IntPtr.Zero) != 0) throw new InvalidOperationException();
        hold = 0;
        power = 0;
        gain = 1;
    }

    public void Process(short[] frame) => Process(frame, true, true);

    public void Process(short[] frame, bool filter, bool amplify)
    {
        if (!filter && !amplify) return;
        for (int offset = 0; offset < Voice.Samples; offset += Block)
        {
            for (int i = 0; i < Block; i++) buffer[i] = frame[offset + i];
            float speech = filter ? rnnoise_process_frame(state, buffer, buffer) : 1;
            if (amplify) Normalize(frame, offset, speech);
            else for (int i = 0; i < Block; i++)
                frame[offset + i] = (short)Math.Max(short.MinValue, Math.Min(short.MaxValue, buffer[i]));
        }
    }

    private void Normalize(short[] frame, int offset, float speech)
    {
        double energy = 0, peak = 0;
        foreach (double sample in buffer)
        {
            energy += sample * sample;
            peak = Math.Max(peak, Math.Abs(sample));
        }
        energy /= Block;
        // Learn levels only from speech. Keep the gain steady over consonants and brief pauses.
        if (speech >= 0.55f && energy > 32 * 32)
        {
            double rate = energy > power ? 0.30 : 0.035;
            power += rate * (energy - power);
            hold = 22;
        }
        else if (hold > 0) hold--;

        double target = hold == 0 ? 1 : Math.Min(MaxGain, SpeechRms / Math.Sqrt(power));
        double next = gain + (target - gain) * (target < gain ? 0.25 : 0.085);
        // Look at the entire block before applying a ramp. A soft knee catches sudden transients.
        next = Math.Min(next, PeakLimit / Math.Max(1, peak));
        double step = (next - gain) / Block;
        const double knee = 23000;
        const double range = PeakLimit - knee;
        for (int i = 0; i < Block; i++)
        {
            gain += step;
            double sample = buffer[i] * gain;
            double over = Math.Abs(sample) - knee;
            if (over > 0)
                sample = Math.Sign(sample) * (knee + range * over / (range + over));
            frame[offset + i] = (short)Math.Round(sample);
        }
        gain = next;
    }

    public void Dispose()
    {
        if (state == IntPtr.Zero) return;
        rnnoise_destroy(state);
        state = IntPtr.Zero;
    }
}
