using System;
using System.IO;
using System.Linq;
using System.Net;
using System.Net.Security;
using System.Net.Sockets;
using System.Security.Authentication;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using System.Threading;
using System.Threading.Tasks;

namespace Zvonilka;

internal interface IVoiceLink : IDisposable
{
    string Protocol { get; }
    void Send(byte[] frame, int length);
    int Receive(byte[] frame);
    void Abort();
}

internal sealed class Connection : IVoiceLink
{
    private readonly TcpClient socket;
    public readonly SslStream Stream;

    private Connection(TcpClient socket, RemoteCertificateValidationCallback? validate)
    {
        this.socket = socket;
        socket.NoDelay = true;
        socket.ReceiveTimeout = socket.SendTimeout = 6000;
        Stream = new SslStream(socket.GetStream(), false, validate);
    }

    public string Protocol => "TCP · TLS";

    public void Send(byte[] frame, int length) => Stream.Write(frame, 0, length);

    public int Receive(byte[] frame)
    {
        ReadFully(frame, 2);
        int size = (frame[0] << 8) | frame[1];
        if (size > frame.Length) throw new InvalidDataException();
        ReadFully(frame, size);
        return size;
    }

    public static Connection Join(Invitation invite, CancellationToken token, int port = Invitation.Port, int timeoutMs = 10000)
    {
        var client = new TcpClient(invite.Address.AddressFamily);
        var label = $"tcp#{NetworkLog.Next()} {NetworkLog.Address(invite.Address)}";
        string stage = "connect";
        var watch = System.Diagnostics.Stopwatch.StartNew();
        try
        {
            using var cancel = token.Register(client.Close);
            using var timeout = new Timer(_ => client.Close(), null, timeoutMs, Timeout.Infinite);
            client.Connect(invite.Address, port);
            stage = "tls";
            var call = new Connection(client, (_, certificate, _, _) => certificate != null &&
                Invitation.Fingerprint(certificate.GetRawCertData()).SequenceEqual(invite.Pin));
            call.Stream.AuthenticateAsClient("zvonilka.local", null, SslProtocols.None, false);
            stage = "room";
            call.Stream.Write(invite.Ticket, 0, invite.Ticket.Length);
            if (call.Stream.ReadByte() != 1) throw new AuthenticationException();
            NetworkLog.Add($"{label} ready {watch.ElapsedMilliseconds}ms");
            return call;
        }
        catch (Exception ex)
        {
            client.Close();
            string reason = token.IsCancellationRequested ? "cancelled" :
                watch.ElapsedMilliseconds >= timeoutMs - 10 ? "timeout" : NetworkLog.Error(ex);
            NetworkLog.Add($"{label} {stage} {reason} {watch.ElapsedMilliseconds}ms");
            throw;
        }
    }

    internal static Connection Accept(TcpClient client, X509Certificate2 certificate, byte[] ticket)
    {
        var call = new Connection(client, null);
        call.Stream.AuthenticateAsServer(certificate, false, SslProtocols.None, false);
        byte[] received = new byte[ticket.Length];
        call.ReadFully(received, received.Length);
        int difference = 0;
        for (int i = 0; i < received.Length; i++) difference |= received[i] ^ ticket[i];
        if (difference != 0) throw new AuthenticationException();
        call.Stream.WriteByte(1);
        return call;
    }

    public void ReadFully(byte[] buffer, int count)
    {
        int pos = 0;
        while (pos < count)
        {
            int read = Stream.Read(buffer, pos, count - pos);
            if (read == 0) throw new EndOfStreamException();
            pos += read;
        }
    }

    public void Abort() => socket.Close();
    public void Dispose()
    {
        Abort();
        Stream.Dispose();
    }
}

internal sealed class Room : IDisposable
{
    private readonly TcpListener listener;
    private readonly X509Certificate2 certificate;
    private readonly byte[] ticket = new byte[16];
    internal int Port => ((IPEndPoint)listener.LocalEndpoint).Port;

    public Room(IPAddress? bind = null, int port = Invitation.Port)
    {
        using (var rng = RandomNumberGenerator.Create()) rng.GetBytes(ticket);
        using var key = new ECDsaCng(256);
        var request = new CertificateRequest("CN=zvonilka.local", key, HashAlgorithmName.SHA256);
        var now = DateTimeOffset.UtcNow;
        using var temp = request.CreateSelfSigned(now.AddMinutes(-5), now.AddDays(1));
        // Windows Schannel on .NET Framework needs a key accessible through its key provider.
        certificate = new X509Certificate2(temp.Export(X509ContentType.Pfx));
        bool dual = bind == null && Socket.OSSupportsIPv6;
        listener = new TcpListener(bind ?? (dual ? IPAddress.IPv6Any : IPAddress.Any), port)
        { ExclusiveAddressUse = true };
        if (dual) listener.Server.DualMode = true;
        try { listener.Start(8); }
        catch { certificate.Dispose(); throw; }
    }

    public Invitation Invite(IPAddress address) =>
        new Invitation(address, Invitation.Fingerprint(certificate.RawData), ticket);

    // Guests know the shared room secret. Only the creator has this signing key.
    internal byte[] Prove(byte[] challenge)
    {
        using var key = certificate.GetECDsaPrivateKey();
        return certificate.RawData.Concat(key.SignData(challenge, HashAlgorithmName.SHA256)).ToArray();
    }

    internal async Task Serve(Action<IVoiceLink> accept, CancellationToken token)
    {
        using var stop = token.Register(listener.Stop);
        var slots = new SemaphoreSlim(12);
        while (!token.IsCancellationRequested)
        {
            var client = await listener.AcceptTcpClientAsync().ConfigureAwait(false);
            if (!slots.Wait(0)) { client.Close(); continue; }
            _ = Task.Run(() =>
            {
                try
                {
                    Connection link;
                    using (token.Register(client.Close))
                    using (var timer = new Timer(_ => client.Close(), null, 5500, Timeout.Infinite))
                        link = Connection.Accept(client, certificate, ticket);
                    accept(link);
                }
                catch (Exception ex) { NetworkLog.Add("tcp incoming " + NetworkLog.Error(ex)); client.Close(); }
                finally { slots.Release(); }
            });
        }
    }

    public Connection WaitForGuest(CancellationToken token)
    {
        using var stop = token.Register(listener.Stop);
        while (true)
        {
            token.ThrowIfCancellationRequested();
            TcpClient peer = listener.AcceptTcpClient();
            try
            {
                using var abort = token.Register(peer.Close);
                using var timeout = new Timer(_ => peer.Close(), null, 6000, Timeout.Infinite);
                var call = Connection.Accept(peer, certificate, ticket);
                listener.Stop();
                return call;
            }
            catch (Exception ex) when (ex is IOException || ex is AuthenticationException ||
                ex is SocketException || ex is ObjectDisposedException)
            {
                // A bad or incomplete handshake must not consume the invitation.
                peer.Close();
            }
        }
    }

    public void Dispose()
    {
        listener.Stop();
        certificate.Dispose();
    }
}
