using System;
using System.Collections.Concurrent;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Net.Security;
using System.Net.Sockets;
using System.Runtime.Serialization;
using System.Runtime.Serialization.Json;
using System.Security.Cryptography;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using Org.BouncyCastle.Tls;

namespace Zvonilka;

[DataContract]
internal sealed class TurnAccess
{
    private static readonly string PassFile = Path.Combine(Environment.GetFolderPath(
        Environment.SpecialFolder.LocalApplicationData), "Zvonilka", "turn-pilot-pass");
    private static readonly HttpClient Http = new(new HttpClientHandler { AllowAutoRedirect = false, UseCookies = false })
        { Timeout = TimeSpan.FromSeconds(5), MaxResponseContentBufferSize = 16384 };
    internal static bool Enabled => File.Exists(PassFile);
    [DataMember(Name = "username")] internal string User = "";
    [DataMember(Name = "credential")] internal string Password = "";
    [DataMember(Name = "ticket")] internal string? Ticket = null;

    internal static async Task<TurnAccess> Get(string room, string? guestTicket, CancellationToken token)
    {
        string pass;
        if (guestTicket != null)
        {
            if (!System.Text.RegularExpressions.Regex.IsMatch(guestTicket, @"\A[A-Za-z0-9_-]{43}\z")) throw new InvalidDataException();
            pass = guestTicket;
        }
        else
        {
            if (!Enabled || new FileInfo(PassFile).Length != 64) throw new IOException("TURN host access unavailable");
            pass = File.ReadAllText(PassFile);
            if (!System.Text.RegularExpressions.Regex.IsMatch(pass, @"\A[a-f0-9]{64}\z")) throw new InvalidDataException();
        }
        using var request = new HttpRequestMessage(HttpMethod.Post, "https://zvonilka-turn-pilot.moseenkowam.workers.dev/v1/ice");
        request.Headers.Authorization = new System.Net.Http.Headers.AuthenticationHeaderValue("Bearer", pass);
        request.Headers.Add("X-Turn-Room", room);
        request.Content = new ByteArrayContent(Array.Empty<byte>());
        using var response = await Http.SendAsync(request, token).ConfigureAwait(false);
        response.EnsureSuccessStatusCode();
        using var stream = await response.Content.ReadAsStreamAsync().ConfigureAwait(false);
        var access = (TurnAccess)new DataContractJsonSerializer(typeof(TurnAccess)).ReadObject(stream);
        if (string.IsNullOrEmpty(access.User) || string.IsNullOrEmpty(access.Password)) throw new InvalidDataException();
        return access;
    }
}

internal sealed class TurnTransport : DatagramTransport, IDisposable
{
    private const string Server = "turn.cloudflare.com";
    private readonly Socket socket;
    private readonly bool tls;
    private SslStream? stream;
    private readonly BlockingCollection<TurnPacket> replies = new(16);
    private readonly BlockingCollection<byte[]> media = new(64);
    private readonly object writer = new();
    private readonly CancellationTokenSource stop = new();
    private readonly byte[] user;
    private byte[] realm = Array.Empty<byte>(), nonce = Array.Empty<byte>(), key = Array.Empty<byte>();
    private volatile IPEndPoint? peer;
    private byte[] address = Array.Empty<byte>();
    private int closed;
    private int refreshSeconds = 180;
    internal IPEndPoint Local { get; private set; } = null!;
    internal string Name => tls ? "TURN TLS 443" : "TURN UDP 3478";

    private TurnTransport(TurnAccess access, bool tls)
    {
        this.tls = tls;
        user = Encoding.UTF8.GetBytes(access.User);
        socket = new Socket(AddressFamily.InterNetwork, tls ? SocketType.Stream : SocketType.Dgram,
            tls ? ProtocolType.Tcp : ProtocolType.Udp) { SendTimeout = 3000 };
    }

    internal static TurnTransport Allocate(TurnAccess access, bool tls, CancellationToken token)
    {
        var t = new TurnTransport(access, tls);
        try
        {
            using var abort = token.Register(t.Close);
            t.socket.Connect(Server, tls ? 443 : 3478);
            if (tls)
            {
                t.socket.NoDelay = true;
                t.stream = new SslStream(new NetworkStream(t.socket, false));
                t.stream.AuthenticateAsClient(Server);
            }
            _ = Task.Factory.StartNew(t.ReadLoop, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);
            var proto = new byte[] { 17, 0, 0, 0 };
            var challenge = t.Exchange(3, TurnPacket.Make(3, null, (0x19, proto)));
            if (challenge.Error != 401) throw new IOException("TURN challenge " + challenge.Error);
            t.realm = challenge.Need(0x14);
            t.nonce = challenge.Need(0x15);
            using var hash = MD5.Create();
            t.key = hash.ComputeHash(Encoding.UTF8.GetBytes(access.User + ":" + Encoding.UTF8.GetString(t.realm) + ":" + access.Password));
            var ok = t.Request(3, 0x19, proto);
            t.Local = ok.Endpoint(0x16);
            t.SetLifetime(ok);
            token.ThrowIfCancellationRequested();
            return t;
        }
        catch { t.Close(); throw; }
    }

    private void SetLifetime(TurnPacket response)
    {
        var b = response.Need(0x0d);
        if (b.Length != 4) throw new InvalidDataException();
        int seconds = IPAddress.NetworkToHostOrder(BitConverter.ToInt32(b, 0));
        if (seconds < 30) throw new IOException("TURN lease too short");
        refreshSeconds = Math.Min(180, seconds / 2);
    }

    internal void Permit(IPEndPoint target)
    {
        address = TurnPacket.Address(target);
        peer = target;
        Request(8, 0x12, address);
        _ = Refresh();
    }

    private async Task Refresh()
    {
        try
        {
            while (!stop.IsCancellationRequested)
            {
                await Task.Delay(refreshSeconds * 1000, stop.Token).ConfigureAwait(false);
                SetLifetime(Request(4, 0x0d, new byte[] { 0, 0, 2, 88 }));
                Request(8, 0x12, address);
            }
        }
        catch (Exception) { Close(); }
    }

    private TurnPacket Request(int method, int tag, byte[] value)
    {
        for (int i = 0; i < 2; i++)
        {
            var query = TurnPacket.Make(method, key, (tag, value), (6, user), (0x14, realm), (0x15, nonce));
            var response = Exchange(method, query);
            if (response.Error == 438 && response.Get(0x15) is byte[] fresh) { nonce = fresh; continue; }
            if (response.Type != (method | 0x100)) throw new IOException("TURN request " + method + " error " + response.Error);
            if (!response.Valid(key)) throw new InvalidDataException("TURN message integrity");
            return response;
        }
        throw new IOException("TURN expired nonce");
    }

    private TurnPacket Exchange(int method, byte[] message)
    {
        for (int attempt = 0; attempt < (tls ? 1 : 2); attempt++)
        {
            Write(message);
            var timer = System.Diagnostics.Stopwatch.StartNew();
            int wait = tls ? 2400 : 500 << attempt;
            while (timer.ElapsedMilliseconds < wait)
            {
                if (!replies.TryTake(out var response, Math.Max(1, wait - (int)timer.ElapsedMilliseconds))) break;
                if ((response.Type == (0x100 | method) || response.Type == (0x110 | method)) &&
                    response.Matches(message)) return response;
            }
        }
        throw new IOException("TURN timeout " + method);
    }

    private void Write(byte[] b)
    {
        lock (writer)
        {
            if (closed != 0) throw new EndOfStreamException();
            if (tls) stream!.Write(b, 0, b.Length);
            else if (socket.Send(b) != b.Length) throw new EndOfStreamException();
        }
    }

    private void Fill(byte[] b, int start, int end)
    {
        while (start < end)
        {
            int n = stream!.Read(b, start, end - start);
            if (n == 0) throw new EndOfStreamException();
            start += n;
        }
    }

    private void ReadLoop()
    {
        byte[] b = new byte[4096];
        try
        {
            while (closed == 0)
            {
                int n;
                if (tls)
                {
                    Fill(b, 0, 20);
                    n = 20 + TurnPacket.Word(b, 2);
                    if (n > b.Length) break;
                    Fill(b, 20, n);
                }
                else n = socket.Receive(b);
                try
                {
                    var packet = new TurnPacket(b.AsSpan(0, n).ToArray());
                    if (packet.Type == 0x17)
                    {
                        if (packet.Endpoint(0x12).Equals(peer) && packet.Get(0x13) is byte[] frame &&
                            frame.Length >= 13 && frame.Length <= 1400) media.TryAdd(frame);
                    }
                    else replies.TryAdd(packet);
                }
                catch (InvalidDataException) { }
            }
        }
        catch (Exception) { }
        finally { Close(); }
    }

    public int GetReceiveLimit() => 1400;
    public int GetSendLimit() => 1400;
    public void Send(byte[] data, int offset, int count)
    {
        if (count > GetSendLimit() || peer == null) throw new InvalidDataException();
        Write(TurnPacket.Make(0x16, null, (0x12, address), (0x13, data.AsSpan(offset, count).ToArray())));
    }
    public int Receive(byte[] buffer, int offset, int count, int waitMillis)
    {
        if (!media.TryTake(out var frame, waitMillis == 0 ? Timeout.Infinite : waitMillis))
        {
            if (media.IsCompleted) throw new EndOfStreamException();
            return -1;
        }
        if (frame.Length > count) throw new InvalidDataException();
        Buffer.BlockCopy(frame, 0, buffer, offset, frame.Length);
        return frame.Length;
    }
    public void Close()
    {
        if (Interlocked.Exchange(ref closed, 1) != 0) return;
        stop.Cancel();
        // A UDP socket close alone leaves a live allocation until expiry.
        if (!tls && Local != null)
        {
            try
            {
                socket.Send(TurnPacket.Make(4, key, (0x0d, new byte[4]), (6, user), (0x14, realm), (0x15, nonce)));
            }
            catch (Exception) { }
        }
        socket.Close();
        stream?.Dispose();
        replies.CompleteAdding();
        media.CompleteAdding();
    }
    public void Dispose() => Close();
}
