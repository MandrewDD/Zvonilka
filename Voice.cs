using System;
using System.IO;
using Concentus;
using Concentus.Enums;

namespace Zvonilka;

// One length-prefixed Opus frame per write. A zero length is a muted heartbeat.
internal sealed class Voice : IDisposable
{
    public const int Rate = 48000, Samples = 960;
    private readonly IOpusEncoder encoder;
    private readonly IOpusDecoder decoder;
    private readonly byte[] outgoing = new byte[1277], incoming = new byte[1275];
    private readonly IVoiceLink connection;

    public Voice(IVoiceLink connection)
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
        connection.Send(outgoing, size + 2);
    }

    public void ResetInput() => encoder.ResetState();

    public bool Receive(short[] output)
    {
        int size = connection.Receive(incoming);
        if (size == 0) return false;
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
