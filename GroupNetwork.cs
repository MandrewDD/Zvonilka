using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Net;
using System.Net.Sockets;
using System.Threading;
using System.Threading.Tasks;
using Org.BouncyCastle.Tls;
using Org.BouncyCastle.Utilities;

namespace Zvonilka;

// One bound UDP port for the lifetime of the invitation. Keep a separate
// authenticated DTLS association and a bounded receive queue for each endpoint.
internal sealed class UdpHub
{
    private readonly Punch punch;
    private readonly Offer offer;
    private readonly ConcurrentDictionary<IPEndPoint, Port> ports = new();
    private readonly byte[] request, response;
    private readonly CancellationToken token;
    public UdpHub(Punch punch, Offer offer, CancellationToken token)
    {
        this.punch = punch;
        this.offer = offer;
        this.token = token;
        request = offer.Probe(false);
        response = offer.Probe(true);
    }

    private sealed class Port : DatagramTransport
    {
        private readonly UdpHub hub;
        private readonly IPEndPoint address;
        internal readonly BlockingCollection<byte[]> Packets = new(40);
        private int closed;

        public Port(UdpHub hub, IPEndPoint address) { this.hub = hub; this.address = address; }
        public int GetReceiveLimit() => 1472;
        public int GetSendLimit() => 1400;
        public void Send(byte[] data, int offset, int length) =>
            hub.punch.SharedSocket.SendTo(data, offset, length, SocketFlags.None, address);
        public int Receive(byte[] buffer, int offset, int count, int waitMillis)
        {
            if (!Packets.TryTake(out var bytes, waitMillis == 0 ? Timeout.Infinite : waitMillis))
            {
                if (Packets.IsCompleted) throw new EndOfStreamException();
                return -1;
            }
            if (bytes.Length > count) throw new InvalidDataException();
            Buffer.BlockCopy(bytes, 0, buffer, offset, bytes.Length);
            return bytes.Length;
        }
        public void Close()
        {
            if (Interlocked.Exchange(ref closed, 1) != 0) return;
            hub.ports.TryRemove(address, out _);
            Packets.CompleteAdding();
        }
    }

    private void SendProbe(IPEndPoint target)
    {
        try { punch.SharedSocket.SendTo(response, target); }
        catch (Exception ex) when (ex is SocketException or ObjectDisposedException) { }
    }
    public void Probe(IPEndPoint target)
    {
        _ = Task.Run(async () =>
        {
            for (int i = 0; i < 12 && !token.IsCancellationRequested && !ports.ContainsKey(target); i++)
            {
                SendProbe(target);
                await Task.Delay(180, token);
            }
        });
    }

    public void Run(Action<IVoiceLink> accept)
    {
        var socket = punch.SharedSocket;
        byte[] buffer = new byte[2048];
        var clock = System.Diagnostics.Stopwatch.StartNew();
        try
        {
            while (!token.IsCancellationRequested)
            {
                if (clock.ElapsedMilliseconds > 12000) { punch.Refresh(); clock.Restart(); }
                if (!socket.Poll(150000, SelectMode.SelectRead)) continue;
                EndPoint source = new IPEndPoint(IPAddress.Any, 0);
                int n;
                try { n = socket.ReceiveFrom(buffer, ref source); }
                catch (SocketException) { continue; }
                var ep = (IPEndPoint)source;
                if (n == request.Length && Arrays.FixedTimeEquals(n, request, 0, buffer, 0))
                {
                    if (!ports.ContainsKey(ep) && ports.Count < 12)
                    {
                        var port = new Port(this, ep);
                        if (ports.TryAdd(ep, port))
                            _ = Task.Run(() =>
                            {
                                try { accept(new UdpLink(port, true, offer, "UDP · DTLS")); }
                                catch (Exception) { port.Close(); }
                            });
                    }
                    if (ports.ContainsKey(ep)) SendProbe(ep);
                }
                else if (n >= 13 && n <= 1472 && buffer[0] >= 20 && buffer[0] <= 25 && ports.TryGetValue(ep, out var active))
                {
                    byte[] packet = new byte[n];
                    Buffer.BlockCopy(buffer, 0, packet, 0, n);
                    try { active.Packets.TryAdd(packet); } catch (InvalidOperationException) { }
                }
            }
        }
        finally { foreach (var port in ports.Values) port.Close(); }
    }
}

internal static class GroupNetwork
{
    public static string Link(Offer offer) => offer.Link.Replace("join/zv2_", "join/zv3_");
    public static Offer Parse(string text)
    {
        text = text.Trim();
        const string scheme = "zvonilka://join/";
        if (text.StartsWith(scheme, StringComparison.OrdinalIgnoreCase)) text = text.Substring(scheme.Length);
        if (text.StartsWith("zv1_") || text.StartsWith("zv2_"))
            throw new FormatException("Это старое приглашение. Обновите Звонилку у создателя и запросите новую ссылку.");
        if (!text.StartsWith("zv3_", StringComparison.Ordinal))
            throw new FormatException("Скопируйте ссылку на комнату и нажмите «Войти в комнату».");
        return Offer.Parse("zv2_" + text.Substring(4));
    }

    public static async Task Host(Conference call, bool online, CancellationToken token,
        IPAddress? bind = null, int port = Invitation.Port, bool simulateBlocked = false)
    {
        var local = bind == null ? Router.Addresses() : new[] { bind };
        var v4 = local.FirstOrDefault(a => a.AddressFamily == AddressFamily.InterNetwork);
        var v6 = local.FirstOrDefault(a => a.AddressFamily == AddressFamily.InterNetworkV6 && Invitation.IsPublic(a));
        using var room = Listen(bind, port, online);
        call.TcpPort = room.Port;
        using var lease = CancellationTokenSource.CreateLinkedTokenSource(token);
        var mapped = new TaskCompletionSource<IPAddress?>(TaskCreationOptions.RunContinuationsAsynchronously);
        if (online && bind == null && room.Port == Invitation.Port && v4 != null && !Invitation.IsPublic(v4))
            _ = Task.Run(() => Router.MapAsync(ip => mapped.TrySetResult(ip), lease.Token));
        else mapped.TrySetResult(null);
        using var punch = online && v4 != null && !simulateBlocked ? TryPunch(bind) : null;
        var deadline = Task.Delay(3000, token);
        if (punch != null && bind == null) await Discover(punch, token);
        await Task.WhenAny(mapped.Task, deadline);
        token.ThrowIfCancellationRequested();
        var ips = new[] { mapped.Task.IsCompleted ? mapped.Task.Result : null, v6, v4 }.OfType<IPAddress>()
            .Concat(local).Distinct().Take(4).ToArray();
        if (ips.Length == 0) throw new InvalidOperationException("Нет доступного сетевого адаптера.");
        var offer = new Offer(room.Invite(ips[0]), ips, punch?.Candidates(v4) ?? Array.Empty<IPEndPoint>());
        void Accept(IVoiceLink link) => call.Accept(link, room, token);
        var tcp = room.Serve(Accept, token);
        UdpHub? hub = punch == null ? null : new UdpHub(punch, offer, token);
        if (hub != null) _ = Task.Run(() => hub.Run(Accept));
        if (online)
        {
            _ = Standby(call, offer, hub, Accept, token);
            _ = Standby(call, offer, hub, Accept, token);
            if (TurnRoute.CanHost)
            {
                // Accept a burst of guests without waiting for a new WebSocket per join.
                _ = Standby(call, offer, hub, Accept, token, turn: true);
                _ = Standby(call, offer, hub, Accept, token, turn: true);
            }
        }
        call.Invite = offer;
        call.Status = "";
        try
        {
            try { await tcp; }
            catch (SocketException) when (online && !token.IsCancellationRequested)
            {
                // Keep the encrypted fallback and UDP reachable if the listener fails.
                await Task.Delay(Timeout.Infinite, token);
            }
        }
        finally { lease.Cancel(); }
    }

    private static Room Listen(IPAddress? bind, int port, bool online)
    {
        try { return new Room(bind, port); }
        catch (SocketException) when (online && bind == null)
        {
            // A local port conflict must not prevent registration of a cloud room.
            return new Room(IPAddress.Loopback, 0);
        }
    }

    private static Punch? TryPunch(IPAddress? bind = null)
    {
        try { return new Punch(bind); }
        catch (Exception ex) when (ex is SocketException or NotSupportedException) { return null; }
    }

    private static async Task Discover(Punch punch, CancellationToken token)
    {
        try { await Task.Run(() => punch.Discover(token)); }
        catch (SocketException) { token.ThrowIfCancellationRequested(); }
    }

    private static async Task Standby(Conference call, Offer offer, UdpHub? hub, Action<IVoiceLink> accept, CancellationToken token, bool turn = false)
    {
        int pause = 500;
        while (!token.IsCancellationRequested)
        {
            Relay? socket = null;
            try
            {
                socket = await Relay.Open(offer, true, token, group: true, turn: turn) ?? throw new IOException();
                if (!turn) Interlocked.Increment(ref call.Waiting);
                try { await socket.WaitPair(true, token); }
                finally { if (!turn) Interlocked.Decrement(ref call.Waiting); }
                _ = Handle(socket);
                socket = null;
                pause = 500;
            }
            catch (Exception)
            {
                socket?.Dispose();
                if (token.IsCancellationRequested) return;
                await Task.Delay(pause, token);
                pause = Math.Min(15000, pause * 2);
            }
        }

        async Task Handle(Relay pair)
        {
            using (pair)
            using (var limit = CancellationTokenSource.CreateLinkedTokenSource(token))
            {
                limit.CancelAfter(22000);
                try
                {
                    Action<IPEndPoint>? probe = hub == null ? null : hub.Probe;
                    if (turn) accept(await TurnRoute.Negotiate(pair, offer, true, false, limit.Token));
                    else accept(await pair.Listen(offer, null, limit.Token, probe));
                }
                catch (Exception) { }
            }
        }
    }

    // TCP connections can race safely: only the chosen link gets a signed greeting.
    internal static async Task<IVoiceLink> Connect(Offer offer, bool online, CancellationToken token,
        int port = Invitation.Port, bool skipTcp = false, bool relayOnly = false, bool localTest = false,
        bool preferTls = false, bool skipTurn = false)
    {
        if (online && TurnRoute.Enabled && !skipTurn && TurnRoute.PreferTurn)
        {
            var firstChoice = await TurnRoute.TryGuest(offer, preferTls, token);
            if (firstChoice != null) return firstChoice;
            skipTurn = true;
        }
        if (!skipTcp && !relayOnly)
        {
            using var race = CancellationTokenSource.CreateLinkedTokenSource(token);
            var tasks = offer.Addresses.Select(ip => Task.Run(() => Connection.Join(
                new Invitation(ip, offer.Tcp.Pin, offer.Tcp.Ticket), race.Token, port, 2000))).ToList();
            while (tasks.Count > 0)
            {
                var first = await Task.WhenAny(tasks);
                tasks.Remove(first);
                try
                {
                    var tcp = await first;
                    race.Cancel();
                    foreach (var pending in tasks) _ = Discard(pending);
                    return tcp;
                }
                catch (Exception) { token.ThrowIfCancellationRequested(); }
            }
        }
        if (!online) throw new IOException("TCP unavailable");
        using var punch = !relayOnly && offer.Udp.Length > 0 ? TryPunch() : null;
        var discovery = punch == null || localTest ? Task.CompletedTask : Discover(punch, token);
        using var limit = CancellationTokenSource.CreateLinkedTokenSource(token);
        var paired = Pair(offer, limit.Token);
        await discovery;
        token.ThrowIfCancellationRequested();
        var udp = punch == null ? null : Task.Run(() => punch.Connect(offer, false, limit.Token));
        if (udp != null && await Task.WhenAny(udp, paired) == udp && udp.Status == TaskStatus.RanToCompletion)
        {
            limit.Cancel();
            _ = Discard(paired);
            return await udp;
        }
        using var relay = await paired;
        if (udp != null)
        {
            if (relay != null && punch?.External != null)
                try { await relay.Signal(offer.Reply(punch.External), token); } catch (Exception) { }
            int probeWindow = !localTest && punch?.External == null && relay != null ? 1400 : 3500;
            await Task.WhenAny(udp, Task.Delay(probeWindow, token));
            if (!udp.IsCompleted) limit.Cancel();
            try { return await udp; } catch (Exception) { token.ThrowIfCancellationRequested(); }
        }
        if (TurnRoute.Enabled && !skipTurn)
        {
            var turn = await TurnRoute.TryGuest(offer, preferTls, token);
            if (turn != null) return turn;
        }
        if (relay == null) throw new IOException("Relay unavailable");
        await relay.Signal(offer.RelayRequest, token);
        return await relay.Secure(offer, false, token);
    }

    private static async Task Discard<T>(Task<T> task) where T : IDisposable?
    {
        try { (await task)?.Dispose(); } catch (Exception) { }
    }
    private static async Task<Relay?> Pair(Offer offer, CancellationToken token)
    {
        var socket = await Relay.Open(offer, false, token, group: true);
        if (socket == null) return null;
        try { await socket.WaitPair(false, token); return socket; }
        catch (Exception) { socket.Dispose(); return null; }
    }
}
