using System;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Net;
using System.Threading;
using System.Threading.Tasks;

namespace Zvonilka;

internal sealed class RouteInfo
{
    internal static readonly RouteInfo Unknown = new(0, "Подключение…");
    internal static readonly RouteInfo Host = new(1, "Создатель");
    internal static readonly RouteInfo Tcp = new(2, "Напрямую · TCP");
    internal static readonly RouteInfo Udp = new(3, "Напрямую · UDP");
    internal static readonly RouteInfo TurnUdp = new(4, "TURN · UDP");
    internal static readonly RouteInfo TurnTls = new(5, "TURN · TLS");
    internal static readonly RouteInfo WebSocket = new(6, "WebSocket");
    internal static readonly RouteInfo Ice = new(8, "Напрямую · ICE UDP");
    private static readonly RouteInfo[] Known = { Unknown, Host, Tcp, Udp, TurnUdp, TurnTls, WebSocket, Unknown, Ice };
    internal readonly byte Code;
    internal readonly string Text;
    internal readonly Guid Via;
    private RouteInfo(byte code, string text, Guid via = default)
        { Code = code; Text = text; Via = via; }
    internal static RouteInfo Through(Participant p) => new(7, "Через " + p.Name, p.Id);
    internal static RouteInfo From(byte value) => value < Known.Length ? Known[value] : Unknown;
    internal static RouteInfo From(string protocol) => protocol switch
    {
        "UDP · DTLS" => Udp,
        IceRoute.Protocol => Ice,
        "TCP · TLS" => Tcp,
        "TURN UDP 3478 · DTLS" => TurnUdp,
        "TURN TLS 443 · DTLS" => TurnTls,
        "Cloudflare · DTLS" => WebSocket,
        _ => Unknown
    };
}

internal sealed partial class PeerPipe
{
    private readonly CancellationTokenSource lifetime = new();
    internal CancellationToken End => lifetime.Token;
    internal readonly Guid Session = Guid.NewGuid();
    internal readonly TaskCompletionSource<Guid> RemoteSession = new(TaskCreationOptions.RunContinuationsAsynchronously);
    internal static bool IsCloud(string protocol) => protocol.StartsWith("TURN ", StringComparison.Ordinal) ||
        protocol.StartsWith("Cloudflare", StringComparison.Ordinal);
    internal bool Cloud => IsCloud(link.Protocol);
    internal volatile bool CanHelp;
    internal volatile PeerPipe? ActivePath;
    internal RouteInfo? Through;
    internal RouteInfo Route
    {
        get
        {
            var path = ActivePath;
            return path?.Through ?? RouteInfo.From(path?.Protocol ?? link.Protocol);
        }
    }
}

internal sealed partial class Conference
{
    private const byte RoutesVersion = 0xA4, Upgrade = 8, Ping = 9, Pong = 10,
        ProbeAddress = 11, Volunteer = 12, RequestBridge = 13, OpenBridge = 14,
        BridgeReady = 15, BridgePacket = 16, CloseBridge = 17;
    private readonly Stopwatch roomClock = Stopwatch.StartNew();
    private long clockOffset;
    internal TimeSpan Elapsed => TimeSpan.FromMilliseconds(Math.Max(0, roomClock.ElapsedMilliseconds + Interlocked.Read(ref clockOffset)));
    private bool localTest, internet;
    internal Action<IPEndPoint>? ReturnProbe;
    internal bool AllowForwarding;
    internal int RetryDirectMs = 45000;
    internal int FirstCheckMs = 4500;
    internal int PathChanges;
    internal bool TestStartViaCloud;
    internal bool TestIceListener;
    internal int TestIceDelayMs;

    // An optional suffix keeps the original room roster readable by 0.5.3.
    private void WriteRoutes(BinaryWriter w, PeerPipe[] peers)
    {
        w.Write(RoutesVersion);
        w.Write(roomClock.ElapsedMilliseconds);
        w.Write(peers.Any(p => p.CanHelp && !p.Cloud));
        foreach (var p in peers)
        {
            var route = p.Route;
            int via = route.Via == Guid.Empty ? -1 : Array.FindIndex(peers, x => x.User.Id == route.Via);
            if (route.Via != Guid.Empty && via < 0) route = RouteInfo.Unknown;
            p.User.Channel = route;
            w.Write(route.Code);
            w.Write((byte)(via + 1));
        }
    }

    private void ReadRoutes(BinaryReader r, Participant[] next, PeerPipe source)
    {
        next[0].Channel = RouteInfo.Host;
        if (r.BaseStream.Position == r.BaseStream.Length)
        {
            Me.Channel = source.Route;
            return;
        }
        if (r.ReadByte() != RoutesVersion) return;
        long elapsed = r.ReadInt64();
        source.HelpersAvailable = r.ReadBoolean();
        if (elapsed < 0 || elapsed > TimeSpan.FromDays(3650).TotalMilliseconds) throw new InvalidDataException();
        for (int i = 1; i < next.Length; i++)
        {
            byte code = r.ReadByte(), via = r.ReadByte();
            if (code == 7 && (via == 0 || via == i || via >= next.Length)) throw new InvalidDataException();
            next[i].Channel = code == 7 ? RouteInfo.Through(next[via]) : RouteInfo.From(code);
        }
        var session = new Guid(r.ReadBytes(16));
        source.SupportsIce = r.BaseStream.Position < r.BaseStream.Length && r.ReadByte() == 1;
        if (source.RemoteSession.TrySetResult(session))
            Interlocked.Exchange(ref clockOffset, elapsed - roomClock.ElapsedMilliseconds);
        if (internet && AllowForwarding && !source.Cloud && !source.CanHelp)
        {
            source.CanHelp = true;
            source.Post(new byte[] { Volunteer });
        }
    }

    private async Task Optimize(PeerPipe primary, Offer offer, int port, bool skipTcp)
    {
        var token = primary.End;
        try
        {
            if (await Task.WhenAny(primary.RemoteSession.Task, Task.Delay(15000, token)) != primary.RemoteSession.Task) return;
            var session = await primary.RemoteSession.Task;
            await Task.Delay(FirstCheckMs, token);
            while (!token.IsCancellationRequested)
            {
                if (primary.ActivePath is not { Through: null })
                {
                    try
                    {
                        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
                        timeout.CancelAfter(IceRoute.RetryLimitMs);
                        var candidate = await GroupNetwork.Connect(offer, true, timeout.Token, port, skipTcp,
                            localTest: localTest, directProbe: ep => primary.Post(AddressMessage(ProbeAddress, Guid.Empty, ep)),
                            control: primary);
                        _ = Task.Run(() => StartUpgrade(primary, candidate, offer, session, null));
                        // A successful TLS handshake can still lead to a poor media path.
                        await Task.Delay(5500, token);
                    }
                    catch (Exception) { token.ThrowIfCancellationRequested(); }
                    if (primary.ActivePath == null) await TryBridge(primary, offer, session);
                }
                await Task.Delay(RetryDirectMs, token);
            }
        }
        catch (OperationCanceledException) { }
    }

    private void StartUpgrade(PeerPipe primary, IVoiceLink candidate, Offer offer, Guid session, RouteInfo? via)
    {
        using (candidate)
        try
        {
            using (var limit = CancellationTokenSource.CreateLinkedTokenSource(primary.End))
            {
                limit.CancelAfter(3500);
                using var abort = limit.Token.Register(candidate.Abort);
                byte[] challenge = Guid.NewGuid().ToByteArray();
                PeerPipe.SendOne(candidate, new[] { Upgrade }.Concat(session.ToByteArray()).Concat(challenge).ToArray());
                Verify(offer, challenge, PeerPipe.ReadOne(candidate));
                limit.Token.ThrowIfCancellationRequested();
            }
            RunMedia(primary, candidate, via);
        }
        catch (Exception) { /* The old path is still live. */ }
    }

    private void AcceptUpgrade(byte[] hello, IVoiceLink candidate, Room room, CancellationToken token,
        PeerPipe? expected = null, RouteInfo? via = null)
    {
        if (hello.Length != 33 || token.IsCancellationRequested) return;
        var session = ReadId(hello, 1);
        var primary = links.FirstOrDefault(p => p.Session == session);
        if (primary == null || !primary.Cloud || (expected != null && expected != primary)) return;
        var route = RouteInfo.From(candidate.Protocol);
        if (via == null && route != RouteInfo.Tcp && route != RouteInfo.Udp && route != RouteInfo.Ice) return;
        PeerPipe.SendOne(candidate, new[] { Proof }.Concat(room.Prove(hello.Skip(17).ToArray())).ToArray());
        RunMedia(primary, candidate, via);
    }

    // Control messages continue over the original link. Only speech moves to the new
    // link. Four fresh round trips must succeed before either endpoint uses it.
    private void RunMedia(PeerPipe primary, IVoiceLink link, RouteInfo? via)
    {
        using var path = new PeerPipe(link, primary.User) { Through = via };
        int ack = 0, sent = 0, good = 0, received = 0;
        async Task Monitor()
        {
            try
            {
                while (!path.End.IsCancellationRequested)
                {
                    int seq = Interlocked.Increment(ref sent);
                    bool active = primary.ActivePath == path;
                    // Probe voice-sized packets first, then use short heartbeats.
                    byte[] probe = new byte[active ? 5 : 320];
                    probe[0] = Ping;
                    BitConverter.GetBytes(seq).CopyTo(probe, 1);
                    path.Post(probe);
                    await Task.Delay(active ? 600 : 350, path.End);
                    if (!active && seq >= 6 && Volatile.Read(ref received) < 4) break;
                    if (Volatile.Read(ref ack) != seq)
                    {
                        good = 0;
                        if (!active || seq - Volatile.Read(ref ack) >= 2) break;
                    }
                    else if (!active && ++good >= 4 && Volatile.Read(ref received) >= 4)
                    {
                        var old = primary.ActivePath;
                        if (old != null && (via != null || old.Through == null)) break;
                        if (Interlocked.CompareExchange(ref primary.ActivePath, path, old) != old) break;
                        old?.Abort();
                        Interlocked.Increment(ref PathChanges);
                        Announce();
                    }
                }
            }
            catch (OperationCanceledException) { }
            finally { path.Abort(); }
        }
        var monitor = Monitor();
        try
        {
            path.Run((data, off, n) =>
            {
                if (data[off] == Speech)
                {
                    if (Volatile.Read(ref received) >= 3) Handle(primary, data, off, n);
                    return;
                }
                if (n != 5 && !(n == 320 && data[off] == Ping)) throw new InvalidDataException();
                int seq = BitConverter.ToInt32(data, off + 1);
                if (data[off] == Ping)
                {
                    Interlocked.Increment(ref received);
                    path.Post(new[] { Pong }.Concat(BitConverter.GetBytes(seq)).ToArray());
                }
                else if (data[off] == Pong && seq == Volatile.Read(ref sent)) Volatile.Write(ref ack, seq);
            }, primary.End);
        }
        finally
        {
            path.Abort();
            monitor.GetAwaiter().GetResult();
            if (Interlocked.CompareExchange(ref primary.ActivePath, null, path) == path)
                Announce();
        }
    }
}
