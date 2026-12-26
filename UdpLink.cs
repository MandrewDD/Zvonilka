using System;
using System.Diagnostics;
using System.IO;
using System.Net.Sockets;
using Org.BouncyCastle.Tls;
using Org.BouncyCastle.Tls.Crypto.Impl.BC;
using Org.BouncyCastle.Utilities;

namespace Zvonilka;

// DTLS authenticates both endpoints with the invitation secret. The probes only
// select a candidate pair. No audio is sent before the DTLS handshake completes.
internal sealed class UdpLink : IVoiceLink
{
    private const int Suite = CipherSuite.TLS_ECDHE_PSK_WITH_CHACHA20_POLY1305_SHA256;
    private static readonly byte[] Identity = { 0x5a, 0x56, 2 };
    private sealed class Client : PskTlsClient
    {
        public Client(byte[] key) : base(new BcTlsCrypto(), Identity, key) { }
        protected override ProtocolVersion[] GetSupportedVersions() => ProtocolVersion.DTLSv12.Only();
        protected override int[] GetSupportedCipherSuites() => new[] { Suite };
        public override int GetHandshakeTimeoutMillis() => 8500;
    }

    private sealed class Keys : TlsPskIdentityManager
    {
        private readonly byte[] key;
        public Keys(byte[] key) => this.key = key;
        public byte[] GetHint() => Array.Empty<byte>();
        public byte[]? GetPsk(byte[] id) => Arrays.AreEqual(Identity, id) ? (byte[])key.Clone() : null;
    }

    private sealed class Server : PskTlsServer
    {
        public Server(byte[] key) : base(new BcTlsCrypto(), new Keys(key)) { }
        protected override ProtocolVersion[] GetSupportedVersions() => ProtocolVersion.DTLSv12.Only();
        protected override int[] GetSupportedCipherSuites() => new[] { Suite };
        public override int GetHandshakeTimeoutMillis() => 8500;
    }

    private sealed class Transport : DatagramTransport
    {
        private readonly Socket socket;
        private readonly byte[] response, request;
        private readonly bool host;
        public Transport(Socket socket, bool host, Offer offer)
        {
            this.socket = socket;
            this.host = host;
            response = offer.Probe(host);
            request = offer.Probe(!host);
        }

        public int GetReceiveLimit() => 1472;
        public int GetSendLimit() => 1400;
        public void Send(byte[] data, int offset, int count) => socket.Send(data, offset, count, SocketFlags.None);
        public void Close() => socket.Close();

        public int Receive(byte[] data, int offset, int count, int waitMillis)
        {
            var clock = Stopwatch.StartNew();
            while (true)
            {
                long remaining = waitMillis == 0 ? 1000 : waitMillis - clock.ElapsedMilliseconds;
                if (remaining <= 0) return -1;
                if (!socket.Poll((int)Math.Min(remaining, 1000) * 1000, SelectMode.SelectRead)) continue;
                int n;
                try { n = socket.Receive(data, offset, count, SocketFlags.None); }
                catch (SocketException ex) when (ex.SocketErrorCode == SocketError.MessageSize) { continue; }
                if (n == request.Length && Arrays.FixedTimeEquals(n, request, 0, data, offset))
                {
                    // The first response may have been lost before the guest started DTLS.
                    if (host) socket.Send(response);
                    continue;
                }
                if (n >= 13 && data[offset] >= 20 && data[offset] <= 25) return n;
            }
        }
    }

    private readonly DatagramTransport transport;
    private readonly DtlsTransport channel;
    private readonly byte[] message = new byte[1400];
    private readonly object sendLock = new object();
    private bool stopped;
    public string Protocol { get; }

    public UdpLink(Socket socket, bool host, Offer offer)
        : this(new Transport(socket, host, offer), host, offer, "UDP · DTLS") { }

    internal UdpLink(DatagramTransport transport, bool host, Offer offer, string protocol)
    {
        this.transport = transport;
        Protocol = protocol;
        channel = host ? new DtlsServerProtocol().Accept(new Server(offer.MediaKey()), transport)
                       : new DtlsClientProtocol().Connect(new Client(offer.MediaKey()), transport);
    }

    public void Send(byte[] frame, int length)
    {
        lock (sendLock)
        {
            if (stopped) throw new EndOfStreamException();
            channel.Send(frame, 0, length);
        }
    }

    public int Receive(byte[] frame)
    {
        int n = channel.Receive(message, 0, message.Length, 8500);
        if (n < 2)
        {
            NetworkLog.Add($"{Protocol} {(n < 0 ? "receive-timeout" : "short-frame")}");
            throw new EndOfStreamException();
        }
        int size = (message[0] << 8) | message[1];
        if (size == 0xffff) { NetworkLog.Add(Protocol + " peer-stop"); throw new EndOfStreamException(); }
        if (size != n - 2 || size > frame.Length) throw new InvalidDataException();
        Buffer.BlockCopy(message, 2, frame, 0, size);
        return size;
    }

    public void Abort()
    {
        lock (sendLock)
        {
            if (stopped) return;
            stopped = true;
            try { channel.Send(new byte[] { 255, 255 }, 0, 2); }
            catch (Exception e) when (e is IOException or SocketException or ObjectDisposedException) { }
            finally { transport.Close(); }
        }
    }
    public void Dispose()
    {
        try { channel.Close(); }
        catch (Exception e) when (e is IOException or SocketException or ObjectDisposedException) { }
        finally { Abort(); }
    }
}
