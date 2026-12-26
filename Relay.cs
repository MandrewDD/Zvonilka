using System;
using System.IO;
using System.Net;
using System.Net.WebSockets;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using Org.BouncyCastle.Tls;

namespace Zvonilka;

// The Worker sees a random-looking rendezvous ID and forwards DTLS records.
// This socket is never given the invitation or the key used to encrypt speech.
internal sealed class Relay : DatagramTransport, IDisposable
{
    private const string DefaultOrigin = "wss://zvonilka-rooms.moseenkowam.workers.dev";
    internal static string Origin = Environment.GetEnvironmentVariable("ZVONILKA_RELAY") ?? DefaultOrigin;
    private readonly ClientWebSocket ws = new ClientWebSocket();
    private readonly byte[] readBuffer = new byte[1472];
    private Task<(WebSocketMessageType Kind, int Size)>? pending;
    private int closed;
    private bool transferred;
    private readonly string label;
    private int sent, received, sentBytes, receivedBytes, lastRead = Environment.TickCount;
    private Relay(bool host, bool turn, bool ice) =>
        label = $"wss#{NetworkLog.Next()} {(host ? "host" : "guest")}{(ice ? "/ice" : turn ? "/turn" : "")}";
    internal string Traffic => $"{label} tx={sent}/{sentBytes}B rx={received}/{receivedBytes}B idle={unchecked((uint)(Environment.TickCount - lastRead))}ms";

    internal static string GroupOrigin = Environment.GetEnvironmentVariable("ZVONILKA_GROUPS") ??
        "wss://zvonilka-groups.moseenkowam.workers.dev";
    public static async Task<Relay?> Open(Offer offer, bool host, CancellationToken token, bool diagnostic = false, bool group = false, bool turn = false, bool ice = false)
    {
        if (!Uri.TryCreate(group ? GroupOrigin : Origin, UriKind.Absolute, out var origin) ||
            !(origin.Scheme == "wss" || (origin.Scheme == "ws" && origin.IsLoopback)) ||
            origin.UserInfo.Length > 0 || origin.PathAndQuery != "/" || origin.Fragment.Length > 0)
            return null;
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
        timeout.CancelAfter(4800);
        var url = new Uri(origin, host ? "/v1/host" : "/v1/guest");
        string channel = ice ? offer.IceRoomId : turn ? offer.TurnRoomId : offer.RoomId;
        try
        {
            try { return await Connect(url, channel, timeout.Token, host, turn, ice).ConfigureAwait(false); }
            catch (WebSocketException ex) when (Status(ex) is 404 or >= 500)
            {
                // An edge may briefly return an error while a new deployment propagates.
                await Task.Delay(450, timeout.Token).ConfigureAwait(false);
                return await Connect(url, channel, timeout.Token, host, turn, ice).ConfigureAwait(false);
            }
        }
        catch (Exception) when (!diagnostic) { return null; }
    }

    internal static int Status(WebSocketException ex) =>
        ex.InnerException is WebException { Response: HttpWebResponse response } ? (int)response.StatusCode : 0;

    private static async Task<Relay> Connect(Uri url, string roomId, CancellationToken token, bool host, bool turn, bool ice)
    {
        var channel = new Relay(host, turn, ice);
        try
        {
            channel.ws.Options.AddSubProtocol(roomId);
            channel.ws.Options.KeepAliveInterval = TimeSpan.FromSeconds(20);
            await channel.ws.ConnectAsync(url, token).ConfigureAwait(false);
            if (channel.ws.SubProtocol != roomId) throw new IOException();
            NetworkLog.Add(channel.label + " open");
            return channel;
        }
        catch (Exception ex)
        {
            NetworkLog.Add(channel.label + " open failed " + NetworkLog.Error(ex));
            channel.Close();
            throw;
        }
    }

    private async Task<(WebSocketMessageType Kind, int Size)> ReadMessage(CancellationToken token)
    {
        int count = 0;
        while (true)
        {
            if (count >= readBuffer.Length) throw new InvalidDataException();
            var space = new ArraySegment<byte>(readBuffer, count, readBuffer.Length - count);
            var result = await ws.ReceiveAsync(space, token).ConfigureAwait(false);
            if (result.MessageType == WebSocketMessageType.Close)
            {
                NetworkLog.Add($"{Traffic} remote-close code={(int?)result.CloseStatus}");
                throw new EndOfStreamException();
            }
            count += result.Count;
            if (!result.EndOfMessage) continue;
            lastRead = Environment.TickCount;
            received++;
            receivedBytes += count;
            return (result.MessageType, count);
        }
    }

    public async Task Signal(string message, CancellationToken token)
    {
        using var limit = CancellationTokenSource.CreateLinkedTokenSource(token);
        limit.CancelAfter(3000);
        await ws.SendAsync(new ArraySegment<byte>(Encoding.ASCII.GetBytes(message)),
            WebSocketMessageType.Text, true, limit.Token).ConfigureAwait(false);
        sent++;
        sentBytes += message.Length;
    }

    internal async Task WaitPair(bool host, CancellationToken token)
    {
        using var limit = CancellationTokenSource.CreateLinkedTokenSource(token);
        if (!host) limit.CancelAfter(6500);
        while (true)
        {
            var message = ReadMessage(limit.Token);
            if (host && await Task.WhenAny(message, Task.Delay(20000, limit.Token)) != message)
            {
                await Signal("ping", limit.Token);
                limit.CancelAfter(7000);
            }
            var signal = await message;
            if (signal.Kind != WebSocketMessageType.Text) throw new InvalidDataException();
            string text = Encoding.ASCII.GetString(readBuffer, 0, signal.Size);
            if (text == "ready") { NetworkLog.Add(label + " paired"); return; }
            if (text != "pong" || !host) throw new IOException();
            limit.CancelAfter(Timeout.Infinite);
        }
    }

    internal async Task<string> ReadSignal(CancellationToken token)
    {
        var signal = await ReadMessage(token).ConfigureAwait(false);
        if (signal.Kind != WebSocketMessageType.Text || signal.Size > 100) throw new InvalidDataException();
        return Encoding.ASCII.GetString(readBuffer, 0, signal.Size);
    }

    public async Task<IVoiceLink> Listen(Offer offer, Punch? punch, CancellationToken token, Action<System.Net.IPEndPoint>? probe = null)
    {
        using var abort = token.Register(Close);
        while (true)
        {
            var text = await ReadSignal(token).ConfigureAwait(false);
            if (text == offer.RelayRequest) return await Secure(offer, true, token).ConfigureAwait(false);
            var ep = offer.ReadReply(text);
            punch?.SetReply(ep);
            probe?.Invoke(ep);
        }
    }

    public async Task<IVoiceLink> Secure(Offer offer, bool host, CancellationToken token)
    {
        using var limit = CancellationTokenSource.CreateLinkedTokenSource(token);
        limit.CancelAfter(12000);
        using var abort = limit.Token.Register(Close);
        var link = await Task.Run(() => new UdpLink(this, host, offer, "Cloudflare · DTLS")).ConfigureAwait(false);
        limit.Token.ThrowIfCancellationRequested();
        transferred = true;
        NetworkLog.Add(Traffic + " DTLS ready");
        return link;
    }

    public int GetReceiveLimit() => readBuffer.Length;
    public int GetSendLimit() => 1400;

    public void Send(byte[] data, int offset, int count)
    {
        try
        {
            var sending = ws.SendAsync(new ArraySegment<byte>(data, offset, count),
                WebSocketMessageType.Binary, true, CancellationToken.None);
            if (!sending.Wait(3000)) { NetworkLog.Add(Traffic + " send-timeout"); Close(); throw new IOException("Relay timeout"); }
            sent++;
            sentBytes += count;
        }
        catch (Exception e) when (e is WebSocketException or AggregateException or InvalidOperationException)
        {
            if (closed == 0) NetworkLog.Add(Traffic + " send " + NetworkLog.Error(e));
            throw new IOException("Relay disconnected", e);
        }
    }

    public int Receive(byte[] data, int offset, int count, int waitMillis)
    {
        // A DTLS timeout may retry the handshake. Keep just one outstanding WebSocket receive.
        try
        {
            pending ??= ReadMessage(CancellationToken.None);
            if (!pending.Wait(waitMillis == 0 ? Timeout.Infinite : waitMillis))
            {
                NetworkLog.Add($"{Traffic} read-timeout {waitMillis}ms state={ws.State}");
                return -1;
            }
            var message = pending.Result;
            pending = null;
            if (message.Kind != WebSocketMessageType.Binary || message.Size > count) throw new InvalidDataException();
            Buffer.BlockCopy(readBuffer, 0, data, offset, message.Size);
            return message.Size;
        }
        catch (AggregateException e)
        {
            if (closed == 0) NetworkLog.Add(Traffic + " receive " + NetworkLog.Error(e));
            throw new IOException("Relay disconnected", e);
        }
    }

    public void Close()
    {
        if (Interlocked.Exchange(ref closed, 1) != 0) return;
        if (transferred) NetworkLog.Add(Traffic + " local-close");
        ws.Abort();
        ws.Dispose();
    }

    public void Dispose()
    {
        if (!transferred) Close();
    }
}
