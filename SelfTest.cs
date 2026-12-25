using System;
using System.IO;
using System.Linq;
using System.Net;
using System.Net.Sockets;
using System.Security.Authentication;
using System.Threading;
using System.Threading.Tasks;

namespace Zvonilka;

internal static class SelfTest
{
    private static void Check(bool result)
    {
        if (!result) throw new Exception("Self-test failed.");
    }

    public static void Run()
    {
        using var limit = new CancellationTokenSource(TimeSpan.FromSeconds(25));
        using var room = new Room(IPAddress.Loopback, 0);
        var raw = room.Invite(IPAddress.Parse("192.168.1.13")).ToString();
        Check(Invitation.Parse(raw).ToString() == raw);
        var v6 = room.Invite(IPAddress.Parse("2001:db8::1")).ToString();
        Check(Invitation.Parse(v6).ToString() == v6);
        try { Invitation.Parse(raw.Substring(1)); Check(false); } catch (FormatException) { }
        Check(!Invitation.IsPublic(IPAddress.Parse("100.99.1.2")));
        int port = room.Port;
        var accepting = Task.Run(() => room.WaitForGuest(limit.Token));
        var invite = room.Invite(IPAddress.Loopback);
        var offer = new Offer(invite, new[] { IPAddress.Parse("10.0.0.3"), IPAddress.Parse("2001:db8::1") },
            new[] { new IPEndPoint(IPAddress.Parse("192.0.2.1"), 50021) });
        Check(Offer.Parse(offer.ToString()).ToString() == offer.ToString());
        var reply = offer.Reply(offer.Udp[0]);
        Check(offer.ReadReply(reply).Equals(offer.Udp[0]));
        try { offer.ReadReply(reply.Substring(0, 10) + "A9" + reply.Substring(12)); Check(false); }
        catch (FormatException) { }
        TestStun();
        TestUdp(invite, limit.Token, false);
        TestUdp(invite, limit.Token, true);
        foreach (var invalid in new[] {
            new Invitation(invite.Address, new byte[32], invite.Ticket),
            new Invitation(invite.Address, invite.Pin, new byte[16])
        })
        {
            try { using var rejected = Connection.Join(invalid, limit.Token, port); Check(false); }
            catch (Exception e) when (e is AuthenticationException || e is IOException) { }
        }
        using var guest = Connection.Join(invite, limit.Token, port);
        using var host = accepting.GetAwaiter().GetResult();
        using var left = new Voice(host);
        using var right = new Voice(guest);
        var pcm = new short[Voice.Samples];
        var result = new short[Voice.Samples];
        for (int i = 0; i < pcm.Length; i++) pcm[i] = (short)(11000 * Math.Sin(i * Math.PI / 48));
        for (int i = 0; i < 100; i++)
        {
            left.Send(pcm);
            right.Send(pcm);
            Check(right.Receive(result) && result.Max() > 1000);
            Check(left.Receive(result) && result.Max() > 1000);
        }
        left.Send(null);
        Check(!right.Receive(result));
        if (System.Net.Sockets.Socket.OSSupportsIPv6)
        {
            using var ipv6 = new Room(IPAddress.IPv6Loopback, 0);
            var ready = Task.Run(() => ipv6.WaitForGuest(limit.Token));
            int serverPort = ipv6.Port;
            using var v6Client = Connection.Join(ipv6.Invite(IPAddress.IPv6Loopback), limit.Token, serverPort);
            using var v6Server = ready.GetAwaiter().GetResult();
        }
        using var waiting = new Room(IPAddress.Loopback, 0);
        using var cancel = new CancellationTokenSource(100);
        try { waiting.WaitForGuest(cancel.Token); Check(false); }
        catch (Exception) when (cancel.IsCancellationRequested) { }
    }

    private static void TestStun()
    {
        using var server = new UdpClient(new IPEndPoint(IPAddress.Loopback, 0));
        using var socket = new UdpClient(new IPEndPoint(IPAddress.Loopback, 0));
        var ep = (IPEndPoint)server.Client.LocalEndPoint;
        var query = new Stun(ep);
        query.Send(socket.Client);
        server.Client.ReceiveTimeout = 1000;
        IPEndPoint from = new IPEndPoint(IPAddress.Any, 0);
        var data = server.Receive(ref from).Concat(new byte[] {
            0, 32, 0, 8, 0, 1, 0x21 ^ 0xcd, 0x12 ^ 0xef, 192 ^ 0x21, 0 ^ 0x12, 2 ^ 0xa4, 1 ^ 0x42
        }).ToArray();
        data[0] = 1;
        data[3] = 12;
        Check(query.Read(data, data.Length, ep)?.ToString() == "192.0.2.1:52719");
        data[10] ^= 1;
        Check(query.Read(data, data.Length, ep) == null);
    }

    private static void TestUdp(Invitation invite, CancellationToken token, bool requireReply)
    {
        using var host = new Punch(IPAddress.Loopback);
        using var guest = new Punch(IPAddress.Loopback);
        // A sink stands in for a NAT dropping the initial guest packets.
        using var sink = new UdpClient(new IPEndPoint(IPAddress.Loopback, 0));
        var target = requireReply ? (IPEndPoint)sink.Client.LocalEndPoint :
            new IPEndPoint(IPAddress.Loopback, host.Port);
        var offer = new Offer(invite, new[] { IPAddress.Loopback }, new[] { target });
        var accepting = Task.Run(() => host.Connect(offer, true, token));
        var joining = Task.Run(() => guest.Connect(offer, false, token));
        if (requireReply)
        {
            Check(sink.Client.Poll(2500000, SelectMode.SelectRead));
            Check(!accepting.IsCompleted && !joining.IsCompleted);
            var reply = offer.Reply(new IPEndPoint(IPAddress.Parse("192.0.2.1"), guest.Port));
            var peer = offer.ReadReply(reply);
            host.SetReply(new IPEndPoint(IPAddress.Loopback, peer.Port));
        }
        using var client = joining.GetAwaiter().GetResult();
        using var server = accepting.GetAwaiter().GetResult();
        using var a = new Voice(client);
        using var b = new Voice(server);
        var signal = Enumerable.Range(0, Voice.Samples).Select(i => (short)(11000 * Math.Sin(i * Math.PI / 48))).ToArray();
        var output = new short[Voice.Samples];
        for (int i = 0; i < 100; i++)
        {
            a.Send(signal);
            b.Send(signal);
            Check(a.Receive(output) && output.Max() > 1000);
            Check(b.Receive(output) && output.Max() > 1000);
        }
        b.Send(null);
        Check(!a.Receive(output));
        client.Abort();
        try { b.Receive(output); Check(false); } catch (EndOfStreamException) { }
    }
}
