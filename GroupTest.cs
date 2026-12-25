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
