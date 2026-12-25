using System;
using System.Collections.Concurrent;
using System.IO;
using System.Threading;
using System.Threading.Tasks;
using Concentus;
using Concentus.Enums;
using NAudio.Wave;

namespace Zvonilka;

// One length-prefixed Opus frame per write. A zero length is a muted heartbeat.
internal sealed class Voice : IDisposable
{
    public const int Rate = 48000, Samples = 960;
    private readonly IOpusEncoder encoder;
    private readonly IOpusDecoder decoder;
    private readonly byte[] outgoing = new byte[1277], incoming = new byte[1275];
    private readonly Connection connection;

    public Voice(Connection connection)
    {
        this.connection = connection;
        OpusCodecFactory.AttemptToUseNativeLibrary = false;
        encoder = OpusCodecFactory.CreateEncoder(Rate, 1, OpusApplication.OPUS_APPLICATION_VOIP);
        encoder.Bitrate = 32000;
        encoder.Complexity = 5;
        decoder = OpusCodecFactory.CreateDecoder(Rate, 1);
    }

    public void Send(short[]? input)
    {
        int size = input == null ? 0 : encoder.Encode(input, Samples, outgoing.AsSpan(2), 1275);
        outgoing[0] = (byte)(size >> 8);
        outgoing[1] = (byte)size;
        connection.Stream.Write(outgoing, 0, size + 2);
    }

    public bool Receive(short[] output)
    {
        connection.ReadFully(incoming, 2);
        int size = (incoming[0] << 8) | incoming[1];
        if (size == 0) return false;
        if (size > incoming.Length) throw new InvalidDataException();
        connection.ReadFully(incoming, size);
        if (decoder.Decode(incoming.AsSpan(0, size), output, Samples, false) != Samples)
            throw new InvalidDataException();
        return true;
    }

    public void Dispose()
    {
        encoder.Dispose();
        decoder.Dispose();
    }
}

internal sealed class AudioCall
{
    private readonly WaveFormat format = new WaveFormat(Voice.Rate, 16, 1);
    private readonly BlockingCollection<short[]> queue = new BlockingCollection<short[]>(4);
    private readonly ConcurrentBag<short[]> pool = new ConcurrentBag<short[]>();
    public volatile bool Muted, Deafened;
    public volatile int LocalLevel, RemoteLevel;
    public volatile bool PeerMuted;
    private volatile bool finished;

    private static int Peak(short[] frame)
    {
        int peak = 0;
        foreach (short value in frame) peak = Math.Max(peak, Math.Abs((int)value));
        return Math.Min(100, (int)(Math.Sqrt(peak / 32768.0) * 160));
    }

    private void Record(object sender, WaveInEventArgs data)
    {
        if (finished || Muted || data.BytesRecorded != Voice.Samples * 2) return;
        if (!pool.TryTake(out var samples)) samples = new short[Voice.Samples];
        Buffer.BlockCopy(data.Buffer, 0, samples, 0, data.BytesRecorded);
        LocalLevel = Peak(samples);
        if (!queue.TryAdd(samples)) pool.Add(samples);
    }

    public void Run(Connection link, CancellationToken token, Action started)
    {
        using var abort = token.Register(link.Abort);
        using var voice = new Voice(link);
        using var input = new WaveInEvent
        {
            DeviceNumber = -1, WaveFormat = format, BufferMilliseconds = 20, NumberOfBuffers = 3
        };
        using var output = new WaveOutEvent { DeviceNumber = -1, DesiredLatency = 60, NumberOfBuffers = 3 };
        var playback = new BufferedWaveProvider(format) { BufferDuration = TimeSpan.FromMilliseconds(200) };
        input.DataAvailable += Record;
        input.RecordingStopped += (_, e) => { if (e.Exception != null) link.Abort(); };
        output.PlaybackStopped += (_, e) => { if (e.Exception != null) link.Abort(); };
        output.Init(playback);
        output.Play();
        input.StartRecording();
        started();
        var writer = Task.Run(() =>
        {
            try
            {
                while (!finished)
                {
                    if (queue.TryTake(out var frame, 500))
                    {
                        if (!Muted) voice.Send(frame);
                        pool.Add(frame);
                    }
                    else if (!finished) voice.Send(null);
                }
            }
            finally { link.Abort(); }
        });
        try
        {
            var decoded = new short[Voice.Samples];
            var bytes = new byte[Voice.Samples * 2];
            while (!token.IsCancellationRequested)
            {
                PeerMuted = !voice.Receive(decoded);
                RemoteLevel = PeerMuted ? 0 : Peak(decoded);
                if (PeerMuted || Deafened) continue;
                Buffer.BlockCopy(decoded, 0, bytes, 0, bytes.Length);
                if (playback.BufferedDuration.TotalMilliseconds > 100) playback.ClearBuffer();
                playback.AddSamples(bytes, 0, bytes.Length);
            }
        }
        finally
        {
            finished = true;
            input.DataAvailable -= Record;
            input.StopRecording();
            link.Abort();
            writer.GetAwaiter().GetResult();
        }
    }
}
