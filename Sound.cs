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

// Only skip sustained near-digital silence. A steady tone or a soft
// consonant is not a reason to discard a frame.
internal sealed class Silence
{
    private int silent;
    internal void Reset() => silent = 0;
    internal bool Keep(short[] samples)
    {
        foreach (int sample in samples)
            if (sample > 8 || sample < -8) { silent = 0; return true; }
        if (silent >= 25) return false;
        silent++;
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
    private readonly short[] samples = new short[Voice.Samples];
    private readonly byte[] opus = new byte[400];
    private readonly Silence silence = new();
    private Conference? room;
    private volatile bool badInput, badOutput;
    private bool testingInput, testingOutput, transmitting, filter, gain;
    private int retryInput, retryOutput;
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
        if (input != null && (!wantInput || badInput)) CloseInput();
        if (output != null && (!wantOutput || badOutput)) CloseOutput();
        if (wantOutput && output == null && retryOutput-- <= 0)
        {
            try
            {
                badOutput = false;
                var player = new WaveOutEvent { DeviceNumber = DeviceChoice.Pick(false, preferences.Output), DesiredLatency = 80, NumberOfBuffers = 4 };
                output = player;
                player.PlaybackStopped += (_, e) => { if (output == player && e.Exception != null) badOutput = true; };
                player.Init(testOut ? (IWaveProvider)new TestTone() : new Mix(call!));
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
                    OpusCodecFactory.AttemptToUseNativeLibrary = false;
                    encoder ??= OpusCodecFactory.CreateEncoder(Voice.Rate, 1, OpusApplication.OPUS_APPLICATION_VOIP);
                    encoder.Bitrate = 32000; encoder.Complexity = 5;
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
                recorder.DataAvailable += Capture;
                recorder.RecordingStopped += (_, e) => { if (input == recorder) badInput = true; };
                recorder.StartRecording();
            }
            catch (Exception) { CloseInput(); retryInput = 24; }
        }
        if (!wantInput || testIn || input == null || Blocked || !preferences.Transmit)
            call?.SetMuted(true);
        Warning = wantOutput && output == null ? "Устройство вывода недоступно." :
            wantInput && input == null ? "Проверьте микрофон и разрешения Windows." : "";
    }

    private void Capture(object sender, WaveInEventArgs data)
    {
        lock (sync)
        {
            if (sender != input || data.BytesRecorded != Voice.Samples * 2) return;
            try
            {
                var call = room;
                if (!testingInput && (call == null || !call.HasListeners || Blocked || Mute || !preferences.Transmit))
                {
                    transmitting = false;
                    call?.SetMuted(true);
                    return;
                }
                if (!transmitting || filter != preferences.Filters || gain != preferences.Gain)
                {
                    filter = preferences.Filters; gain = preferences.Gain;
                    processor!.Reset();
                    silence.Reset();
                    encoder?.ResetState();
                    transmitting = true;
                }
                Buffer.BlockCopy(data.Buffer, 0, samples, 0, data.BytesRecorded);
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
                call.Me.Meter(samples);
                if (!silence.Keep(samples)) return;
                int length = encoder!.Encode(samples, Voice.Samples, opus, opus.Length);
                if (!Blocked && !Mute && preferences.Transmit) call.SendAudio(opus, length);
            }
            catch (Exception) { badInput = true; }
        }
    }

    private void CloseInput()
    {
        WaveInEvent? old;
        lock (sync)
        {
            old = input; input = null;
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
        try { old?.Dispose(); } catch (Exception) { }
    }
    internal void CloseDevices()
    {
        CloseInput(); CloseOutput();
        retryInput = retryOutput = 0;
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
