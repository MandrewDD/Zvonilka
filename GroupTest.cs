using System;
using System.Collections.Generic;
using System.Linq;
using System.Net;
using System.Net.Sockets;
using System.Threading;
using System.Threading.Tasks;

namespace Zvonilka;

internal static class GroupTest
{
    internal static async Task Ice()
    {
        using var limit = new CancellationTokenSource(25000);
        var token = limit.Token;
        using var room = new Room(IPAddress.Loopback, 0);
        var o = new Offer(room.Invite(IPAddress.Loopback), Array.Empty<IPAddress>(), Array.Empty<IPEndPoint>());
        using var pair = await Relay.Open(o, true, token, true, true, ice: true) ?? throw new Exception("ice standby");
        var accept = Task.Run(async () =>
        {
            await pair.WaitPair(true, token);
            return await IceRoute.Negotiate(pair, o, true, token);
        });
        var dial = GroupNetwork.Connect(o, true, token, skipTcp: true);
        await Task.WhenAll(accept, dial);
        using var host = await accept;
        using var guest = await dial;
        if (host.Protocol != IceRoute.Protocol || guest.Protocol != IceRoute.Protocol) throw new Exception("wrong ICE path");
        using var a = new Voice(host);
        using var b = new Voice(guest);
        var pcm = Enumerable.Range(0, 960).Select(i => (short)(7500 * Math.Sin(i * .08))).ToArray();
        var output = new short[960];
        for (int i = 0; i < 120; i++)
        {
            a.Send(pcm);
            b.Send(pcm);
            if (!a.Receive(output) || output.Max() < 300 || !b.Receive(output) || output.Max() < 300)
                throw new Exception("missing ICE audio");
            await Task.Delay(20, token);
        }
        Console.Error.WriteLine("OK ICE, DTLS, 120 bidirectional Opus frames");
    }
    internal static async Task IceFallback()
    {
        // No ICE listener, no direct endpoints and no TURN. ICE must time out
        // independently, leaving the already paired WebSocket usable.
        using var limit = new CancellationTokenSource(24000);
        using var host = new Conference("Test", true);
        using var guest = new Conference("Guest", false) { FirstCheckMs = 30000 };
        var token = limit.Token;
        var serving = host.Run(null, true, token, IPAddress.Loopback, 0);
        Task joining = Task.CompletedTask;
        try
        {
            await Until(() => host.Invite != null && host.Waiting > 0, "host without ICE", token);
            var offer = new Offer(host.Invite!.Tcp, Array.Empty<IPAddress>(), Array.Empty<IPEndPoint>());
            joining = Task.Run(() => guest.Run(offer, true, token, skipTcp: true));
            await Until(() => guest.ViaRelay && guest.Status == "", "WebSocket after ICE timeout", token);
            if (!NetworkLog.Report().Contains("ice guest timeout")) throw new Exception("ICE was not attempted");
            using var codec = Silence.CreateEncoder();
            var pcm = Enumerable.Range(0, 960).Select(i => (short)(5200 * Math.Sin(i * .11))).ToArray();
            var buf = new byte[400];
            guest.SetMuted(false);
            host.SetMuted(false);
            for (int i = 0; i < 25; i++)
            {
                int length = codec.Encode(pcm, 960, buf, buf.Length);
                guest.SendAudio(buf, length);
                host.SendAudio(buf, length);
                await Task.Delay(20, token);
            }
            await Until(() => host.Received >= 20 && guest.Received >= 20, "two-way fallback audio", token);
            if (guest.Reconnects != 0) throw new Exception("unexpected rejoin");
        }
        finally
        {
            limit.Cancel();
            await Task.WhenAny(Task.WhenAll(serving, joining), Task.Delay(2500));
        }
    }

    internal static async Task IceRetry()
    {
        using var limit = new CancellationTokenSource(45000);
        var token = limit.Token;
        using var host = new Conference("Creator", true) { TestIceListener = true, TestIceDelayMs = 3900 };
        using var guest = new Conference("Guest", false) { FirstCheckMs = 30000 };
        var serving = host.Run(null, true, token, IPAddress.Loopback, 0);
        Task joining = Task.CompletedTask;
        try
        {
            await Until(() => host.Invite != null && host.Waiting > 0, "host standby", token);
            var offer = new Offer(host.Invite!.Tcp, Array.Empty<IPAddress>(), Array.Empty<IPEndPoint>());
            var clock = System.Diagnostics.Stopwatch.StartNew();
            joining = Task.Run(() => guest.Run(offer, true, token, skipTcp: true));
            using var codec = Silence.CreateEncoder();
            var pcm = Enumerable.Range(0, 960).Select(i => (short)(5200 * Math.Sin(i * .11))).ToArray();
            var buf = new byte[400];
            for (int round = 0; round < 3; round++)
            {
                if (round > 0) guest.DisconnectForTest();
                await Until(() => guest.Reconnects == round && guest.Connected && guest.Status == "",
                    "room entry " + round, token);
                if (guest.Route != IceRoute.Protocol || guest.PathChanges != 0)
                    throw new Exception($"Expected primary ICE on entry {round}, got {guest.Route}");
                if (round == 0 && clock.ElapsedMilliseconds <= 4200) throw new Exception("Slow exchange not exercised");
                int a = host.Received, b = guest.Received;
                guest.SetMuted(false);
                host.SetMuted(false);
                for (int i = 0; i < 25; i++)
                {
                    int length = codec.Encode(pcm, 960, buf, buf.Length);
                    guest.SendAudio(buf, length);
                    host.SendAudio(buf, length);
                    await Task.Delay(20, token);
                }
                await Until(() => host.Received >= a + 20 && guest.Received >= b + 20,
                    "two-way ICE audio " + round, token);
            }
        }
        finally
        {
            limit.Cancel();
            await Task.WhenAny(Task.WhenAll(serving, joining), Task.Delay(3000));
        }
    }

    internal static async Task IceRoom()
    {
        using var limit = new CancellationTokenSource(40000);
        var token = limit.Token;
        using var host = new Conference("Creator", true) { TestIceListener = true };
        using var first = new Conference("Initial", false);
        using var second = new Conference("Upgrade", false) { TestStartViaCloud = true, FirstCheckMs = 1100 };
        var runs = new List<Task>();
        try
        {
            runs.Add(host.Run(null, true, token, IPAddress.Loopback, 0));
            await Until(() => host.Invite != null && host.Waiting > 0, "host standby", token);
            // Do not give either guest a legacy direct address.
            var offer = new Offer(host.Invite!.Tcp, Array.Empty<IPAddress>(), Array.Empty<IPEndPoint>());
            if (!TurnRoute.Enabled)
            {
                runs.Add(Task.Run(() => first.Run(offer, true, token, skipTcp: true)));
                await Until(() => first.Me.Channel == RouteInfo.Ice, "room via ICE", token);
            }
            runs.Add(Task.Run(() => second.Run(offer, true, token, skipTcp: true)));
            await Until(() => (TurnRoute.Enabled ? second.ViaTurn : second.ViaRelay) && second.Status == "", "cloud", token);
            string original = second.Route;
            await Until(() => second.Me.Channel == RouteInfo.Ice && second.Route == IceRoute.Protocol &&
                host.People.Any(p => p.Id == second.Me.Id && p.Channel == RouteInfo.Ice), "ICE upgrade", token);
            if (!TurnRoute.Enabled)
                await Until(() => first.People.Any(p => p.Id == second.Me.Id && p.Channel == RouteInfo.Ice), "ICE roster", token);
            using var codec = Silence.CreateEncoder();
            var tone = Enumerable.Range(0, 960).Select(i => (short)(6200 * Math.Sin(i * .11))).ToArray();
            var buf = new byte[400];
            async Task Verify()
            {
                int a = host.Received, b = second.Received;
                host.SetMuted(false);
                second.SetMuted(false);
                for (int i = 0; i < 25; i++)
                {
                    int len = codec.Encode(tone, 960, buf, buf.Length);
                    host.SendAudio(buf, len);
                    second.SendAudio(buf, len);
                    await Task.Delay(20, token);
                }
                await Until(() => host.Received >= a + 20 && second.Received >= b + 20, "two-way audio", token);
            }
            await Verify();
            second.DropMediaForTest();
            await Until(() => second.Route == original && second.Me.Channel != RouteInfo.Ice, "cloud recovery", token);
            await Verify();
            if (second.Reconnects != 0 || first.Reconnects != 0) throw new Exception("reconnect");
            Console.Error.WriteLine("OK ICE recovered to " + original + " without rejoin");
            // Losing the WebSocket itself must start a fresh direct race.
            // With TURN enabled either transport could legitimately win.
            if (TurnRoute.Enabled) return;
            second.TestStartViaCloud = false;
            second.FirstCheckMs = 30000;
            second.DisconnectForTest();
            await Until(() => second.Reconnects == 1 && second.Connected && second.Status == "" &&
                second.Route == IceRoute.Protocol, "primary ICE after WebSocket disconnect", token);
            await Verify();
        }
        finally
        {
            limit.Cancel();
            await Task.WhenAny(Task.WhenAll(runs), Task.Delay(3000));
        }
    }

    internal static async Task TestRoutes()
    {
        using var deadline = new CancellationTokenSource(TimeSpan.FromSeconds(65));
        using var volunteer = CancellationTokenSource.CreateLinkedTokenSource(deadline.Token);
        var token = deadline.Token;
        using var host = new Conference("Creator", true);
        using var helper = new Conference("Helper", false);
        using var guest = new Conference("Peer", false) { TestStartViaCloud = true, FirstCheckMs = 1600, RetryDirectMs = 3500 };
        using var direct = new Conference("Direct", false) { TestStartViaCloud = true, FirstCheckMs = 3200 };
        var all = new[] { host, helper, guest, direct };
        var tasks = new List<Task>();
        try
        {
            tasks.Add(host.Run(null, true, token, IPAddress.Loopback, 0, testing: true));
            await Until(() => host.Invite != null && host.Waiting >= 1, "ready", token);
            var offer = host.Invite!;
            tasks.Add(Task.Run(() => helper.Run(offer, true, volunteer.Token, port: host.TcpPort, testing: true)));
            await Until(() => helper.Connected && helper.People.Length == 2, "helper", token);
            // Simulate a guest with no direct path to the creator.
            var blocked = new Offer(offer.Tcp, new[] { IPAddress.Loopback }, Array.Empty<IPEndPoint>());
            tasks.Add(Task.Run(() => guest.Run(blocked, true, token, port: 0, testing: true)));
            tasks.Add(Task.Run(() => direct.Run(offer, true, token, port: host.TcpPort, testing: true)));
            var fallback = TurnRoute.Enabled ? RouteInfo.TurnUdp : RouteInfo.WebSocket;
            bool Original(Conference c) => TurnRoute.Enabled ? c.ViaTurn : c.ViaRelay;
            await Until(() => Original(guest) && Original(direct) && all.All(c => c.People.Length == 4), "cloud audio ready", token);
            if (guest.Me.Channel == RouteInfo.TurnTls) fallback = RouteInfo.TurnTls;
            var directFallback = direct.Me.Channel;
            Console.Error.WriteLine($"Original: {guest.Route}, {direct.Route}");
            var remote = guest.People.Single(p => p.Id == direct.Me.Id);
            remote.Volume = 115;
            await Task.Delay(2000, token);
            if (helper.Forwarded != 0 || !Original(guest)) throw new Exception("forwarding without consent");
            using var codec = Silence.CreateEncoder();
            var tone = Enumerable.Range(0, 960).Select(i => (short)(5500 * Math.Sin(i * .11))).ToArray();
            var buf = new byte[400];
            await Exchange(guest, direct);
            if (!Original(guest) || guest.Reconnects != 0) throw new Exception("failed probe interrupted audio");
            Console.Error.WriteLine("OK failed direct probe, forwarding off");
            helper.AllowForwarding = true;
            await Until(() => all.All(c => c.People.Single(p => p.Id == guest.Me.Id).Channel.Via == helper.Me.Id)
                && direct.PathChanges == 1 && !Original(direct) && guest.PathChanges == 1, "direct and peer routes", token);
            if (direct.Me.Channel != RouteInfo.Udp && direct.Me.Channel != RouteInfo.Tcp) throw new Exception("route mismatch");
            Console.Error.WriteLine($"Routes: {guest.Route}, {direct.Route}");
            async Task Exchange(Conference from, Conference to)
            {
                int before = to.Received;
                from.SetMuted(false);
                for (int i = 0; i < 18; i++)
                {
                    from.SendAudio(buf, codec.Encode(tone, 960, buf, buf.Length));
                    await Task.Delay(20, token);
                }
                await Until(() => to.Received >= before + 10, "audio " + from.Me.Name + " to " + to.Me.Name, token);
                from.SetMuted(true);
            }
            int sent = helper.Forwarded;
            await Exchange(guest, direct);
            if (helper.Forwarded - sent < 10) throw new Exception("audio bypassed relay");
            await Exchange(direct, guest);
            direct.DropMediaForTest();
            await Until(() => Original(direct) && direct.Me.Channel == directFallback, "direct recovery", token);
            volunteer.Cancel();
            await Until(() => Original(guest) && guest.People.Length == 3 &&
                guest.Me.Channel == fallback, "helper departure", token);
            await Exchange(guest, direct);
            await Exchange(direct, guest);
            if (guest.Reconnects != 0 || direct.Reconnects != 0 || !guest.People.Contains(remote) || remote.Volume != 115)
                throw new Exception("unexpected rejoin");
            Console.Error.WriteLine("OK route changes without rejoining");
        }
        finally
        {
            deadline.Cancel();
            await Task.WhenAny(Task.WhenAll(tasks), Task.Delay(3000));
        }
    }
    private static async Task Until(Func<bool> ok, string step, CancellationToken token)
    {
        for (int i = 0; i < 300 && !ok(); i++) await Task.Delay(50, token);
        if (!ok()) throw new Exception("Group test failed: " + step);
        Console.Error.WriteLine("OK " + step);
    }

    internal static async Task Run(bool live)
    {
        if (!live) Relay.GroupOrigin = "";
        using var limit = new CancellationTokenSource(TimeSpan.FromSeconds(90));
        var token = limit.Token;
        var rooms = new List<Conference>();
        var tasks = new List<Task>();
        var host = new Conference("Host", true);
        rooms.Add(host);
        try
        {
            tasks.Add(host.Run(null, true, token, IPAddress.Loopback, 0));
            await Until(() => host.Invite != null, "host", token);
            var o = host.Invite!;
            var ip = IPAddress.Parse("192.0.2.4");
            var wire = GroupNetwork.Link(new Offer(o.Tcp, new[] { ip }, new[] { new IPEndPoint(ip, 55001) }));
            if (GroupNetwork.Parse(wire).RoomId != o.RoomId) throw new Exception("link");
            if (live) await Until(() => host.Waiting >= 1, "public waiting socket", token);
            using var sink = new UdpClient(new IPEndPoint(IPAddress.Loopback, 0));
            var unreachable = new Offer(o.Tcp, new[] { IPAddress.Loopback }, new[] { (IPEndPoint)sink.Client.LocalEndPoint });
            Conference Add(string name, bool udp, bool relay, bool blocked = false)
            {
                var guest = new Conference(name, false);
                rooms.Add(guest);
                tasks.Add(Task.Run(() => guest.Run(blocked ? unreachable : o, true, token, null, blocked ? 0 : host.TcpPort, udp, relay, true)));
                return guest;
            }
            var joining = System.Diagnostics.Stopwatch.StartNew();
            var tcp = Add("TCP", false, false);
            var datagram = Add("UDP", true, false);
            var extra = Add("", false, live);
            var reconnect = Add("Reconnect", false, live);
            var last = Add("Guest", false, false, live);
            await Until(() => rooms.All(c => c.People.Length == 6), "six participants", token);
            Console.Error.WriteLine($"Routes in {joining.ElapsedMilliseconds} ms: " + string.Join(", ", rooms.Skip(1).Select(c => c.Route)));
            bool turn = TurnRoute.Enabled && !TurnRoute.NoHostForTest;
            if (!tcp.Connected || !datagram.Connected || !extra.Connected || tcp.ViaTurn || datagram.ViaTurn ||
                new[] { extra, reconnect, last }.Any(c => c.ViaRelay != (live && !turn) || c.ViaTurn != turn ||
                    (TurnRoute.ForceTls && !c.Route.StartsWith("TURN TLS", StringComparison.Ordinal))) ||
                extra.Me.Name != "Ноу нейм" || rooms.Any(c => c.HostName != "Host")) throw new Exception("wrong paths");
            var overflow = Add("Limit", false, false);
            await Until(() => overflow.Ended, "full room", token);
            rooms.Remove(overflow); overflow.Dispose();
            // Longer than the receive timeout of every voice transport.
            await Task.Delay(9200, token);
            if (rooms.Any(c => c.Reconnects != 0 || !c.Connected || c.Received != 0 || c.People.Length != 6))
                throw new Exception("idle room");
            Console.Error.WriteLine("OK idle room without audio");
            using var codec = Silence.CreateEncoder();
            var silence = new Silence();
            var pcm = Enumerable.Range(0, 960).Select(i => (short)(5500 * Math.Sin(i * .11))).ToArray();
            var buf = new byte[400];
            foreach (var sender in rooms)
            {
                sender.SetMuted(false);
                for (int i = 0; i < 8; i++)
                {
                    int length = silence.Encode(codec, pcm, buf);
                    if (length > 0) sender.SendAudio(buf, length);
                    await Task.Delay(20, token);
                }
                await Until(() => rooms.Where(c => c != sender).All(c => c.People.First(p => p.Id == sender.Me.Id).Audio.BufferedBytes > 0),
                    "fanout " + sender.Me.Name, token);
                if (sender.Me.Audio.BufferedBytes != 0) throw new Exception("echo");
                sender.SetMuted(true);
            }
            var mixer = new Mix(host);
            var output = new byte[1920];
            foreach (var p in host.People) p.Volume = 0;
            mixer.Read(output, 0, output.Length);
            if (output.Any(b => b != 0)) throw new Exception("silent mix");
            var remote = host.People.First(p => p.Id == reconnect.Me.Id);
            foreach (var p in host.People) p.Audio.ClearBuffer();
            var known = new byte[1920];
            Buffer.BlockCopy(pcm, 0, known, 0, known.Length);
            remote.Audio.AddSamples(known, 0, known.Length);
            remote.Volume = 150;
            mixer.Read(output, 0, output.Length);
            if (BitConverter.ToInt16(output, 20) != pcm[10] * 150 / 100) throw new Exception("volume");
            host.Deafened = true;
            remote.Audio.AddSamples(known, 0, known.Length);
            mixer.Read(output, 0, output.Length);
            if (output.Any(b => b != 0)) throw new Exception("speaker mute");
            host.Deafened = false;
            foreach (var c in rooms) c.SetMuted(false);
            var mixes = rooms.Select(c => new Mix(c)).ToArray();
            var heard = new int[rooms.Count];
            var watch = System.Diagnostics.Stopwatch.StartNew();
            for (int i = 0; i < 250; i++)
            {
                int length = silence.Encode(codec, pcm, buf);
                for (int j = 0; j < rooms.Count; j++)
                {
                    if (length > 0) rooms[j].SendAudio(buf, length);
                    mixes[j].Read(output, 0, output.Length);
                    if (output.Any(b => b != 0)) heard[j]++;
                }
                int delay = (i + 1) * 20 - (int)watch.ElapsedMilliseconds;
                if (delay > 0) await Task.Delay(delay, token);
            }
            Console.Error.WriteLine("Active mixed frames: " + string.Join(", ", heard));
            Console.Error.WriteLine("Reconnect counts: " + string.Join(", ", rooms.Select(c => c.Reconnects)));
            if (rooms.Any(c => c.Reconnects != 0 || !c.Connected) || heard.Any(n => n < 150)) throw new Exception("simultaneous speech");
            if (rooms.Any(c => c.Encoded < 250 || c.Received < 150 || c.OutputSignal == 0))
                throw new Exception("audio counters");
            foreach (var c in rooms) c.SetMuted(true);
            reconnect.DisconnectForTest();
            await Until(() => reconnect.Reconnects > 0 && reconnect.Connected && reconnect.Status == "" &&
                host.People.Length == 6 && host.People.Any(p => p.Id == remote.Id && p != remote && p.Volume == 150), "reconnect", token);
            await host.Leave();
            await Until(() => rooms.Skip(1).All(c => c.Ended), "host closes", token);
        }
        finally
        {
            limit.Cancel();
            await Task.WhenAny(Task.WhenAll(tasks), Task.Delay(2000));
            foreach (var c in rooms) c.Dispose();
        }
    }
}
