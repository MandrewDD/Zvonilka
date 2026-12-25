using System;
using System.IO;
using System.Linq;
using System.Net;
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
        using var limit = new CancellationTokenSource(TimeSpan.FromSeconds(15));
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
}
