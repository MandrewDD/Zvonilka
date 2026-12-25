using System;
using System.Collections.Concurrent;
using System.IO;
using System.Linq;
using System.Net;
using System.Net.Sockets;
using System.Threading;
using System.Threading.Tasks;
using Org.BouncyCastle.Tls;

namespace Zvonilka;

// An existing, directly connected volunteer carries opaque DTLS datagrams.
// A separate session secret shared only by the host and the guest protects media.
internal sealed partial class Conference
{
    internal Room? SigningRoom;
    private readonly ConcurrentDictionary<Guid, Bridge> bridges = new();
    private readonly ConcurrentDictionary<Guid, TaskCompletionSource<(Guid, IPEndPoint)>> pending = new();
    private int helping, turnIndex;
    internal int Forwarded;

    private static Offer TunnelOffer(Guid secret, IPEndPoint endpoint) =>
        new(new Invitation(endpoint.Address, Array.Empty<byte>(), secret.ToByteArray()),
            Array.Empty<IPAddress>(), new[] { endpoint });

    private static byte[] AddressMessage(byte type, Guid id, IPEndPoint ep)
    {
        var data = new byte[23];
        data[0] = type;
        id.ToByteArray().CopyTo(data, 1);
        ep.Address.GetAddressBytes().CopyTo(data, 17);
        data[21] = (byte)(ep.Port >> 8);
        data[22] = (byte)ep.Port;
        return data;
    }

    private IPEndPoint? Address(byte[] data, int pos)
    {
        int port = data[pos + 21] * 256 + data[pos + 22];
        var ip = new IPAddress(new[] { data[pos + 17], data[pos + 18], data[pos + 19], data[pos + 20] });
        if (localTest) return IPAddress.IsLoopback(ip) && port > 0 ? new IPEndPoint(ip, port) : null;
        return port >= 1024 && Invitation.IsPublic(ip) ? new IPEndPoint(ip, port) : null;
    }

    private IPEndPoint? DiscoverBridge(Punch punch, CancellationToken token)
    {
        if (localTest) return new IPEndPoint(IPAddress.Loopback, punch.Port);
        punch.Discover(token);
        return punch.External;
    }

    private async Task TryBridge(PeerPipe primary, Offer offer, Guid session)
    {
        if (!primary.HelpersAvailable || primary.End.IsCancellationRequested) return;
        var id = Guid.NewGuid();
        var reply = new TaskCompletionSource<(Guid, IPEndPoint)>(TaskCreationOptions.RunContinuationsAsynchronously);
        pending[id] = reply;
        try
        {
            using var punch = new Punch(localTest ? IPAddress.Loopback : null);
            using var timeout = CancellationTokenSource.CreateLinkedTokenSource(primary.End);
            timeout.CancelAfter(11000);
            var token = timeout.Token;
            using var cancel = token.Register(() => reply.TrySetCanceled());
            var ep = await Task.Run(() => DiscoverBridge(punch, token), token);
            if (ep == null) return;
            primary.Post(AddressMessage(RequestBridge, id, ep));
            var (helperId, target) = await reply.Task;
            var helper = People.FirstOrDefault(p => p.Id == helperId && p != Me);
            if (helper == null) return;
            var candidate = await Task.Run(() => punch.Connect(TunnelOffer(id, target), false, token,
                TunnelOffer(session, target)), token);
            _ = Task.Run(() => StartUpgrade(primary, candidate, offer, session, RouteInfo.Through(helper)));
        }
        catch (Exception) { /* Keep the working cloud route. */ }
        finally { pending.TryRemove(id, out _); }
    }

    private bool RouteControl(PeerPipe source, byte[] data, int off, int n)
    {
        byte type = data[off];
        if (Hosting && type == Volunteer && n == 1)
        {
            if (internet && !source.Cloud && !source.CanHelp) { source.CanHelp = true; Announce(); }
            return true;
        }
        if (type < ProbeAddress || type > CloseBridge || n < 17) return false;
        var id = ReadId(data, off + 1);
        if (type == ProbeAddress && Hosting && source.Cloud && n == 23)
        {
            if (Address(data, off) is IPEndPoint ep && source.PermitProbe()) ReturnProbe?.Invoke(ep);
            return true;
        }
        if (type == RequestBridge && Hosting && source.Cloud && n == 23)
        {
            if (!source.PermitBridge() || Address(data, off) is not IPEndPoint ep) return true;
            Bridge bridge;
            lock (gate)
            {
                if (bridges.Values.Any(b => b.Guest == source)) return true;
                var eligible = links.Where(p => p.CanHelp && !p.Cloud && !bridges.Values.Any(b => b.Carrier == p)).ToArray();
                if (eligible.Length == 0) return true;
                var helper = eligible[(int)((uint)turnIndex++ % eligible.Length)];
                bridge = new Bridge(id, helper, source);
                if (!bridges.TryAdd(id, bridge)) return true;
                helper.Post(AddressMessage(OpenBridge, id, ep));
            }
            _ = Task.Run(() => ServeBridge(bridge));
            return true;
        }
        if (type == OpenBridge && !Hosting && n == 23)
        {
            if (AllowForwarding && internet && !source.Cloud && Address(data, off) is IPEndPoint ep &&
                source.PermitBridge() && Interlocked.CompareExchange(ref helping, 1, 0) == 0)
                _ = Task.Run(() => Forward(source, id, ep));
            return true;
        }
        if (type == BridgeReady && !Hosting && n == 39)
        {
            if (pending.TryGetValue(id, out var waiting) && Address(data, off) is IPEndPoint ep)
                waiting.TrySetResult((ReadId(data, off + 23), ep));
            return true;
        }
        if (!bridges.TryGetValue(id, out var active) || active.Carrier != source) return true;
        if (type == BridgeReady && Hosting && n == 23 && Address(data, off) is IPEndPoint target)
            active.Guest!.Post(AddressMessage(BridgeReady, id, target).Concat(source.User.Id.ToByteArray()).ToArray());
        else if (type == BridgePacket && n >= 30 && n <= 17 + Bridge.Max && data[off + 17] is >= 20 and <= 25)
            active.Push(data, off + 17, n - 17);
        else if (type == CloseBridge) active.Close();
        return true;
    }

    private void ServeBridge(Bridge bridge)
    {
        using var stop = bridge.Carrier.End.Register(bridge.Close);
        using var left = bridge.Guest!.End.Register(bridge.Close);
        try
        {
            using var link = new UdpLink(bridge, true, TunnelOffer(bridge.Guest.Session,
                new IPEndPoint(IPAddress.Loopback, 1)), "Peer Relay · DTLS");
            var hello = PeerPipe.ReadOne(link);
            if (hello[0] == Upgrade)
                AcceptUpgrade(hello, link, SigningRoom!, bridge.Guest.End, bridge.Guest, RouteInfo.Through(bridge.Carrier.User));
        }
        catch (Exception) { }
        finally { bridge.Close(); bridges.TryRemove(bridge.Id, out _); }
    }

    private void Forward(PeerPipe primary, Guid id, IPEndPoint target)
    {
        var bridge = new Bridge(id, primary, null);
        try
        {
            if (!bridges.TryAdd(id, bridge)) return;
            using var punch = new Punch(localTest ? IPAddress.Loopback : null);
            using var timeout = CancellationTokenSource.CreateLinkedTokenSource(primary.End, bridge.Closed);
            timeout.CancelAfter(11000);
            var local = DiscoverBridge(punch, timeout.Token);
            if (local == null) return;
            primary.Post(AddressMessage(BridgeReady, id, local));
            punch.SetReply(target);
            punch.Match(TunnelOffer(id, target), true, timeout.Token);
            timeout.CancelAfter(Timeout.Infinite);
            var socket = punch.SharedSocket;
            using var stop = timeout.Token.Register(socket.Close);
            _ = Task.Run(() =>
            {
                var output = new byte[Bridge.Max];
                try
                {
                    while (!timeout.IsCancellationRequested)
                    {
                        int n = bridge.Receive(output, 0, output.Length, 1000);
                        if (n > 0) socket.Send(output, n, SocketFlags.None);
                    }
                }
                catch (Exception) { bridge.Close(); }
            });
            var input = new byte[1472];
            var idle = System.Diagnostics.Stopwatch.StartNew();
            while (idle.ElapsedMilliseconds < 9000 && !timeout.IsCancellationRequested)
            {
                if (!socket.Poll(250000, SelectMode.SelectRead)) continue;
                int n = socket.Receive(input);
                if (n < 13 || n > Bridge.Max || input[0] < 20 || input[0] > 25) continue;
                bridge.Send(input, 0, n);
                Interlocked.Increment(ref Forwarded);
                idle.Restart();
            }
        }
        catch (Exception) { }
        finally
        {
            bridge.Close();
            bridges.TryRemove(id, out _);
            Volatile.Write(ref helping, 0);
        }
    }

    private sealed class Bridge : DatagramTransport
    {
        internal const int Max = 1150;
        internal readonly Guid Id;
        internal readonly PeerPipe Carrier;
        internal readonly PeerPipe? Guest;
        private readonly byte[] prefix;
        private readonly BlockingCollection<byte[]> incoming = new(48);
        private readonly CancellationTokenSource end = new();
        internal CancellationToken Closed => end.Token;
        private int closed;
        internal Bridge(Guid id, PeerPipe carrier, PeerPipe? guest)
        {
            Id = id; Carrier = carrier; Guest = guest;
            prefix = new[] { BridgePacket }.Concat(id.ToByteArray()).ToArray();
        }
        public int GetSendLimit() => Max;
        public int GetReceiveLimit() => Max;
        public void Send(byte[] data, int off, int n)
        {
            if (n > Max || Closed.IsCancellationRequested) throw new EndOfStreamException();
            var msg = new byte[prefix.Length + n];
            prefix.CopyTo(msg, 0);
            Buffer.BlockCopy(data, off, msg, prefix.Length, n);
            Carrier.Post(msg);
        }
        internal void Push(byte[] data, int off, int n)
        {
            var copy = new byte[n];
            Buffer.BlockCopy(data, off, copy, 0, n);
            try { incoming.TryAdd(copy); } catch (InvalidOperationException) { }
        }
        public int Receive(byte[] buffer, int off, int count, int waitMillis)
        {
            if (!incoming.TryTake(out var bytes, waitMillis == 0 ? Timeout.Infinite : waitMillis))
            {
                if (incoming.IsCompleted) throw new EndOfStreamException();
                return -1;
            }
            if (bytes.Length > count) throw new InvalidDataException();
            Buffer.BlockCopy(bytes, 0, buffer, off, bytes.Length);
            return bytes.Length;
        }
        public void Close()
        {
            if (Interlocked.Exchange(ref closed, 1) != 0) return;
            incoming.CompleteAdding();
            end.Cancel();
            Carrier.Post(new[] { CloseBridge }.Concat(Id.ToByteArray()).ToArray());
        }
    }
}

internal sealed partial class PeerPipe
{
    internal volatile bool HelpersAvailable;
    private int lastProbe = Environment.TickCount - 60000, lastBridge = Environment.TickCount - 60000;
    internal bool PermitProbe() => Permit(ref lastProbe, 3000);
    internal bool PermitBridge() => Permit(ref lastBridge, 10000);
    private static bool Permit(ref int when, uint ms)
    {
        if (unchecked((uint)(Environment.TickCount - when)) < ms) return false;
        when = Environment.TickCount;
        return true;
    }
}
