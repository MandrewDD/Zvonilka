using System;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Runtime.Serialization;
using System.Runtime.Serialization.Json;
using System.Threading;
using System.Windows.Input;
using Concentus;
using Concentus.Enums;
using NAudio.Wave;

namespace Zvonilka;

[DataContract]
internal sealed class Preferences
{
    [DataMember] public string Name = "";
    [DataMember] public string Input = "";
    [DataMember] public string Output = "";
    [DataMember] public bool Filters = true;
    [DataMember] public bool Gain = true;
    [DataMember] public bool Radio;
    [DataMember] public int KeyCode = 0xC0;
    [DataMember] public bool Internet = true;
    [DataMember] public bool AllowForwarding;
    private static string FileName => Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Zvonilka", "settings.json");

    public static Preferences Load()
    {
        try
        {
            using var file = File.OpenRead(FileName);
            if (file.Length > 16384) return new Preferences();
            var p = (Preferences)new DataContractJsonSerializer(typeof(Preferences)).ReadObject(file);
            if (p.KeyCode < 1 || p.KeyCode > 254) p.KeyCode = 0xC0;
            return p;
        }
        catch (Exception) { return new Preferences(); }
    }
    public bool Save()
    {
        try
        {
            Directory.CreateDirectory(Path.GetDirectoryName(FileName));
            using var file = File.Create(FileName);
            new DataContractJsonSerializer(typeof(Preferences)).WriteObject(file, this);
            return true;
        }
        catch (Exception) { return false; }
    }
    public string KeyName => KeyCode switch
    {
        0xC0 => "Ё",
        32 => "Пробел",
        0xa0 => "Лев. Shift",
        0xa1 => "Прав. Shift",
        0xa2 => "Лев. Ctrl",
        0xa3 => "Прав. Ctrl",
        0xa4 => "Лев. Alt",
        0xa5 => "Прав. Alt",
        >= 48 and <= 57 => ((char)KeyCode).ToString(),
        _ => KeyInterop.KeyFromVirtualKey(KeyCode).ToString()
    };
    [DllImport("user32.dll")]
    private static extern short GetAsyncKeyState(int key);
    internal bool Transmit => !Radio || (GetAsyncKeyState(KeyCode) & 0x8000) != 0;
}

internal sealed class DeviceChoice
{
    [DllImport("winmm.dll")] private static extern int waveOutGetNumDevs();
    [DllImport("winmm.dll", ExactSpelling = true)] private static extern int waveOutGetDevCapsW(UIntPtr number, [Out] byte[] caps, int size);
    private static string OutputName(int i)
    {
        var caps = new byte[84];
        if (waveOutGetDevCapsW((UIntPtr)(uint)i, caps, caps.Length) != 0) return "Выход " + (i + 1);
        return System.Text.Encoding.Unicode.GetString(caps, 8, 64).TrimEnd('\0');
    }
    internal readonly int Number;
    internal readonly string Id;
    private DeviceChoice(int n, string id) { Number = n; Id = id; }
    public override string ToString() => Number == -1 ? "По умолчанию в Windows" : Id;
    internal static DeviceChoice[] List(bool mic)
    {
        var options = new System.Collections.Generic.List<DeviceChoice> { new(-1, "") };
        try
        {
            int count = mic ? WaveInEvent.DeviceCount : waveOutGetNumDevs();
            for (int i = 0; i < count; i++)
            {
                string name = mic ? WaveInEvent.GetCapabilities(i).ProductName : OutputName(i);
                string id = name;
                for (int j = 2; options.Any(o => o.Id == id); j++) id = name + " (" + j + ")";
                options.Add(new DeviceChoice(i, id));
            }
        }
        catch (Exception) { }
        return options.ToArray();
    }
    internal static int Pick(bool mic, string id) => List(mic).FirstOrDefault(d => d.Id == id)?.Number ?? -1;
}

// Stop encoding digital silence after 500 ms. For mic noise use Opus DTX
// instead of raising the amplitude threshold and losing quiet speech.
internal sealed class Silence
{
    internal static IOpusEncoder CreateEncoder()
    {
        OpusCodecFactory.AttemptToUseNativeLibrary = false;
        var encoder = OpusCodecFactory.CreateEncoder(Voice.Rate, 1, OpusApplication.OPUS_APPLICATION_VOIP);
        encoder.Bitrate = 32000;
        encoder.Complexity = 5;
        return encoder;
    }
    internal int Encode(IOpusEncoder encoder, short[] samples, byte[] opus)
    {
        if (!Keep(samples)) return 0;
        // Opus may classify even a loud, steady tone as noise. Only allow
        // DTX at low levels and protect the ends of words for another 300 ms.
        foreach (int sample in samples)
            if (sample > 128 || sample < -128) { hangover = 16; break; }
        encoder.UseDTX = hangover == 0;
        if (hangover > 0) hangover--;
        int length = encoder.Encode(samples, Voice.Samples, opus, opus.Length);
        // A one-byte DTX frame has no encoded audio. Don't wrap it in a network packet.
        return length > 1 ? length : 0;
    }
    private int silent, hangover;
    internal void Reset() => silent = hangover = 0;
    internal bool Keep(short[] samples)
    {
        foreach (int sample in samples)
            if (sample > 8 || sample < -8) { silent = 0; return true; }
        if (silent >= 25) return false;
        silent++;
        return true;
    }
}

// WaveIn callbacks need not align with the 20 ms frames expected by Opus.
internal sealed class PcmFrames
{
    internal readonly short[] Samples = new short[Voice.Samples];
    private int used;
    internal void Reset() => used = 0;

    internal bool Read(byte[] source, int length, ref int offset)
    {
        const int size = Voice.Samples * sizeof(short);
        int n = Math.Min(length - offset, size - used);
        Buffer.BlockCopy(source, offset, Samples, used, n);
        offset += n;
        used += n;
        if (used < size) return false;
        used = 0;
        return true;
    }
}

internal sealed class Sound : IDisposable
{
    private readonly Preferences preferences;
    private readonly object sync = new();
    private WaveInEvent? input;
    private WaveOutEvent? output;
    private IOpusEncoder? encoder;
    private MicrophoneProcessor? processor;
    private readonly PcmFrames frames = new();
    private readonly byte[] opus = new byte[400];
    private readonly Silence silence = new();
    private Conference? room;
    private volatile bool badInput, badOutput;
    private bool testingInput, testingOutput, transmitting, filter, gain;
    private int retryInput, retryOutput;
    private volatile int lastInput;
    private Mix? mix;
    private int lastRestart;
    private bool restarted;
    internal volatile bool Mute, Blocked;
    internal volatile int Level;
    internal string Warning = "";
    internal Sound(Preferences preferences) { this.preferences = preferences; }

    public void Update(Conference? call, bool testIn, bool testOut)
    {
        if (room != call || testingInput != testIn || testingOutput != testOut)
        {
            CloseDevices();
            room = call;
            testingInput = testIn;
            testingOutput = testOut;
        }
        bool active = call?.HasListeners == true;
        bool wantInput = testIn || (active && !testOut && !Mute);
        bool wantOutput = testOut || active;
        // An unplugged device can stop issuing callbacks without reporting an error.
        // Digital silence still produces callbacks and must not trigger a restart.
        int now = Environment.TickCount;
        if (input != null && wantInput && unchecked(now - lastInput) > 3000) badInput = true;
        if (output != null && active && mix != null && unchecked(now - mix.LastRead) > 3000) badOutput = true;
        if ((input != null && wantInput && badInput) || (output != null && wantOutput && badOutput))
        {
            restarted = true;
            lastRestart = now;
        }
        if (input != null && (!wantInput || badInput)) CloseInput();
        if (output != null && (!wantOutput || badOutput)) CloseOutput();
        if (wantOutput && output == null && retryOutput-- <= 0)
        {
            try
            {
                badOutput = false;
                var player = new WaveOutEvent { DeviceNumber = DeviceChoice.Pick(false, preferences.Output), DesiredLatency = 80, NumberOfBuffers = 4 };
                output = player;
                player.PlaybackStopped += (_, e) => { if (output == player) badOutput = true; };
                mix = testOut ? null : new Mix(call!);
                player.Init(testOut ? (IWaveProvider)new TestTone() : mix!);
                player.Play();
            }
            catch (Exception) { CloseOutput(); retryOutput = 24; }
        }
        if (wantInput && input == null && retryInput-- <= 0)
        {
            try
            {
                badInput = false;
                if (!testIn)
                {
                    encoder ??= Silence.CreateEncoder();
                }
                processor ??= new MicrophoneProcessor();
                var recorder = new WaveInEvent
                {
                    DeviceNumber = DeviceChoice.Pick(true, preferences.Input),
                    WaveFormat = Mix.Format,
                    BufferMilliseconds = 20,
                    NumberOfBuffers = 4
                };
                input = recorder;
                lastInput = Environment.TickCount;
                recorder.DataAvailable += Capture;
                recorder.RecordingStopped += (_, e) => { if (input == recorder) badInput = true; };
                recorder.StartRecording();
            }
            catch (Exception) { CloseInput(); retryInput = 24; }
        }
        if (!wantInput || testIn || input == null || Blocked || !preferences.Transmit)
        {
            if (!testIn && input != null)
                lock (sync) { transmitting = false; frames.Reset(); }
            call?.SetMuted(true);
        }
        Warning = wantOutput && output == null ? "Устройство вывода недоступно." :
            wantInput && input == null ? "Проверьте микрофон и разрешения Windows." :
            restarted && unchecked((uint)(now - lastRestart)) < 2500 ? "Перезапуск звука…" : "";
    }

    private void Capture(object sender, WaveInEventArgs data)
    {
        lock (sync)
        {
            if (sender != input || data.BytesRecorded <= 0) return;
            lastInput = Environment.TickCount;
            try
            {
                int offset = 0;
                while (offset < data.BytesRecorded)
                {
                    var call = room;
                    if (!testingInput && (call == null || !call.HasListeners || Blocked || Mute || !preferences.Transmit))
                    {
                        frames.Reset();
                        transmitting = false;
                        call?.SetMuted(true);
                        return;
                    }
                    if (!frames.Read(data.Buffer, data.BytesRecorded, ref offset)) break;
                    ProcessFrame(frames.Samples, call);
                }
            }
            catch (Exception) { badInput = true; }
        }
    }

    private void ProcessFrame(short[] samples, Conference? call)
    {
        if (!transmitting || filter != preferences.Filters || gain != preferences.Gain)
        {
            filter = preferences.Filters; gain = preferences.Gain;
            processor!.Reset();
            silence.Reset();
            encoder?.ResetState();
            transmitting = true;
        }
        bool clipped = false;
        if (!testingInput)
        {
            Interlocked.Increment(ref call!.Captured);
            int peak = 0;
            foreach (int sample in samples)
                peak = Math.Max(peak, Math.Abs(sample));
            if (peak > 180) Interlocked.Increment(ref call.InputSignal);
            clipped = peak >= short.MaxValue;
        }
        processor!.Process(samples, filter, gain);
        if (testingInput)
        {
            int max = 0;
            foreach (int sample in samples) max = Math.Max(max, Math.Abs(sample));
            Level = Math.Min(100, (int)(150 * Math.Sqrt(max / 32768.0)));
            return;
        }
        if (Blocked || Mute || !preferences.Transmit) return;
        call!.SetMuted(false);
        call.Me.Meter.Update(samples, Environment.TickCount, clipped);
        int length = silence.Encode(encoder!, samples, opus);
        if (length > 0 && !Blocked && !Mute && preferences.Transmit) call.SendAudio(opus, length);
    }

    private void CloseInput()
    {
        WaveInEvent? old;
        lock (sync)
        {
            old = input; input = null;
            frames.Reset();
            transmitting = false; Level = 0;
            room?.SetMuted(true);
        }
        if (old == null) return;
        old.DataAvailable -= Capture;
        try { old.StopRecording(); } catch (Exception) { }
        try { old.Dispose(); } catch (Exception) { }
    }
    private void CloseOutput()
    {
        var old = output;
        output = null;
        mix = null;
        try { old?.Dispose(); } catch (Exception) { }
    }
    internal void CloseDevices()
    {
        CloseInput(); CloseOutput();
        retryInput = retryOutput = 0;
        restarted = false;
    }
    public void Dispose()
    {
        CloseDevices();
        encoder?.Dispose();
        processor?.Dispose();
    }

    internal sealed class TestTone : IWaveProvider
    {
        public WaveFormat WaveFormat => Mix.Format;
        private int sample;
        public int Read(byte[] buffer, int offset, int count)
        {
            for (int i = 0; i < count; i += 2, sample++)
            {
                double time = sample / (double)Voice.Rate;
                double t = time % 0.4;
                int n = time >= 0.8 ? 0 : (int)(3800 * Math.Sin(2 * Math.PI * (time < 0.4 ? 440 : 660) * t) * Math.Min(1, t * 70) * Math.Exp(-6 * t));
                buffer[offset + i] = (byte)n;
                buffer[offset + i + 1] = (byte)(n >> 8);
            }
            return count;
        }
    }
}
