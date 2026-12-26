using System;
using System.IO;
using System.Linq;
using System.Net;
using System.Net.Http;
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

    // Explicit, separate network test. Never invoked by the offline self-test.
    public static async Task VerifyRelay()
    {
        using var stop = new CancellationTokenSource(TimeSpan.FromSeconds(35));
        var token = stop.Token;
        using var room = new Room(IPAddress.Loopback, 0);
        var ip = IPAddress.Parse("192.0.2.3");
        var offer = new Offer(room.Invite(ip), new[] { ip }, new[] { new IPEndPoint(ip, 50001) });
        using var host = await Relay.Open(offer, true, token, diagnostic: true) ?? throw new IOException("Host unavailable");
        using var guest = await Relay.Open(Offer.Parse(offer.Link), false, token, diagnostic: true) ?? throw new IOException("Join failed");
        try
        {
            using var extra = await Relay.Open(offer, false, token, diagnostic: true);
            throw new IOException("Third participant was not rejected");
        }
        catch (System.Net.WebSockets.WebSocketException ex) when (Relay.Status(ex) == 409) { }
        var listening = host.Listen(offer, null, token);
        await guest.Signal(offer.Reply(offer.Udp[0]), token);
        await guest.Signal(offer.RelayRequest, token);
        using var client = await guest.Secure(offer, false, token);
        using var server = await listening;
        using var a = new Voice(client);
        using var b = new Voice(server);
        var tone = Enumerable.Range(0, Voice.Samples).Select(i => (short)(12000 * Math.Sin(i * 0.08))).ToArray();
        const int frames = 250;
        async Task SendAudio(Voice voice)
        {
            var clock = System.Diagnostics.Stopwatch.StartNew();
            for (int i = 0; i < frames; i++)
            {
                voice.Send(tone);
                int delay = (i + 1) * 20 - (int)clock.ElapsedMilliseconds;
                if (delay > 0) await Task.Delay(delay, token);
            }
            voice.Send(null);
        }
        void ReadAudio(Voice voice)
        {
            var output = new short[Voice.Samples];
            for (int i = 0; i < frames; i++)
                Check(voice.Receive(output) && output.Max() > 500);
            Check(!voice.Receive(output));
        }
        await Task.WhenAll(Task.Run(() => ReadAudio(a)), Task.Run(() => ReadAudio(b)), SendAudio(a), SendAudio(b));
    }

    public static void Run()
    {
        TestNetworkLog();
        TestIceDescriptions();
        Task.Run(CheckUpdates).GetAwaiter().GetResult();
        TestMicrophone();
        TestVoiceMeter();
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
        Check(Offer.Parse(" " + offer.Link + "\r\n").Link == offer.Link);
        Check(Offer.Parse(offer.Link).RoomId == offer.RoomId && offer.RoomId.Length == 47);
        Check(offer.RoomId.Substring(4) != offer.RelayRequest.Substring(6));
        Check(Offer.Parse(raw).Legacy);
        try { Offer.Parse("https://example.com/" + offer.Link); Check(false); } catch (FormatException) { }
        var reply = offer.Reply(offer.Udp[0]);
        try { Offer.Parse(reply); Check(false); } catch (FormatException) { }
        Check(offer.ReadReply(reply).Equals(offer.Udp[0]));
        try { offer.ReadReply(reply.Substring(0, 12) + (reply[12] == 'A' ? "B" : "A") + reply.Substring(13)); Check(false); }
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

    private static void TestIceDescriptions()
    {
        const string credentials = "a=ice-ufrag:test\r\na=ice-pwd:abcdefghijklmnopqrstuv\r\n";
        const string ipv6 = "a=candidate:1 1 UDP 100 2001:db8::1 51000 typ host\r\n";
        const string ipv4 = "a=candidate:2 1 UDP 200 192.168.1.4 51001 typ srflx raddr 0.0.0.0 rport 0\r\n";
        string normalized = IceTransport.Description(credentials + ipv6 + ipv4);
        Check(normalized.Contains("2001:db8::1") && normalized.Contains("192.168.1.4"));
        Check(IceTransport.Description(normalized) == normalized);
        Check(RouteInfo.From(RouteInfo.Ice.Code) == RouteInfo.From(IceRoute.Protocol));
        foreach (var invalid in new[] { ipv4, credentials + ipv4.Replace("192.168.1.4", "localhost"),
            credentials + ipv6.Replace("51000", "0"), credentials + ipv6.Replace("UDP", "TCP"),
            credentials + ipv4.Replace("192.168.1.4", "127.0.0.1"), credentials + ipv6 + "\0" })
        {
            try { IceTransport.Description(invalid); Check(false); }
            catch (InvalidDataException) { }
        }
    }

    private static void TestNetworkLog()
    {
        NetworkLog.Start("test");
        Check(NetworkLog.Address(IPAddress.Parse("100.64.1.1")) == "shared-v4");
        Check(NetworkLog.Address(IPAddress.Parse("192.168.1.1")) == "local-v4");
        Check(NetworkLog.Address(IPAddress.IPv6Loopback) == "loopback");
        Check(NetworkLog.Address(IPAddress.Parse("fd00::1")) == "local-v6");
        Check(NetworkLog.Error(new IOException("private", new SocketException((int)SocketError.ConnectionReset))) ==
            "socket-ConnectionReset");
        for (int i = 0; i < 400; i++) NetworkLog.Add("test " + i);
        NetworkLog.Add(NetworkLog.Error(new IOException("private")));
        string report = NetworkLog.Report();
        Check(report.Split('\n').Length == 360 && report.Contains("test 399") && !report.Contains("private"));
        NetworkLog.Start("self-test");
        Check(!NetworkLog.Report().Contains("test 399"));
    }

    private sealed class UpdateServer : HttpMessageHandler
    {
        internal int Requests;
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken token)
        {
            Requests++;
            if (Requests == 1)
            {
                Check(request.RequestUri.Host == "api.github.com");
                return Task.FromResult(new HttpResponseMessage(HttpStatusCode.Forbidden));
            }
            Check(request.RequestUri.AbsoluteUri == $"https://github.com/{Updater.Repository}/releases/latest/download/update.json");
            return Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK)
            {
                Content = new StringContent("{\"tag_name\":\"v0.5.2\",\"assets\":[{\"name\":\"Zvonilka.exe\",\"size\":100,\"digest\":\"sha256:" +
                    new string('b', 64) + "\"}]}")
            });
        }
    }

    private static async Task CheckUpdates()
    {
        var server = new UpdateServer();
        using var client = new HttpClient(server);
        var release = await Updater.CheckAsync(client);
        Check(server.Requests == 2 && release.Version == new Version(0, 5, 2));
        foreach (var broken in new[] { "{}", "{\"tag_name\":\"v0.5.2\",\"assets\":[]}",
            "{\"tag_name\":\"v0.5.2\",\"assets\":[{\"name\":\"Zvonilka.exe\",\"size\":100,\"digest\":\"sha256:" + new string('x',64) + "\"}]}" })
        {
            try { Updater.ParseRelease(System.Text.Encoding.UTF8.GetBytes(broken)); Check(false); }
            catch (InvalidDataException) { }
        }
    }

    private static void TestVoiceMeter()
    {
        var pcm = new short[Voice.Samples];
        void Tone(int hz, int peak)
        {
            for (int i = 0; i < pcm.Length; i++)
                pcm[i] = (short)(peak * Math.Sin(2 * Math.PI * hz * i / Voice.Rate));
        }
        int now = Environment.TickCount;
        var meter = new VoiceMeter();
        meter.Update(pcm, now);
        Check(!meter.Active(now) && !meter.Loud(now));
        int index = 0;
        foreach (int hz in new[] { 140, 370, 960, 2450, 6200 })
        {
            now = unchecked(now + 300);
            Tone(hz, 5000);
            meter.Update(pcm, now);
            Check(meter.Active(now) && !meter.Loud(now));
            for (int j = 0; j < meter.Count; j++)
                if (j != index) Check(meter.Height(index, now) > meter.Height(j, now));
            index++;
        }
        double normal = meter.Height(4, now);
        Check(meter.Height(4, now + 150) < normal && !meter.Active(now + 240));
        Tone(6200, 19000);
        meter.Update(pcm, now += 300);
        Check(meter.Height(4, now) > normal);
        meter.Update(pcm, now += 20);
        Check(!meter.Loud(now));
        meter.Update(pcm, now += 20);
        Check(meter.Loud(now));
        Tone(370, 3000);
        for (int i = 0; i < 12; i++) meter.Update(pcm, now += 20);
        Check(!meter.Loud(now));
        pcm[0] = short.MinValue;
        meter.Update(pcm, now += 20);
        Check(meter.Loud(now));
        Tone(370, 3000);
        meter.Update(pcm, now += 300, inputClipped: true);
        Check(meter.Loud(now));
        Console.Error.WriteLine("Voice meter: five bands, silence, overload and recovery OK");
    }

    private static void TestMicrophone()
    {
        // Split and coalesced device callbacks must preserve the entire sample stream.
        var input = new PcmFrames();
        var original = Enumerable.Range(0, Voice.Samples * 8).Select(i => (byte)(i % 251)).ToArray();
        var result = new byte[original.Length];
        int consumed = 0, written = 0;
        foreach (int length in new[] { 960, 960, 3840, 221, 1699 })
        {
            var part = original.Skip(consumed).Take(length).ToArray();
            int offset = 0;
            while (input.Read(part, part.Length, ref offset))
            {
                Buffer.BlockCopy(input.Samples, 0, result, written, Voice.Samples * 2);
                written += Voice.Samples * 2;
            }
            consumed += length;
        }
        Check(written == original.Length && original.SequenceEqual(result));
        int position = 0;
        Check(!input.Read(original, 960, ref position));
        input.Reset();
        Check(!input.Read(original, 1920, ref position));
        using var processor = new MicrophoneProcessor();
        var frame = new short[Voice.Samples];
        var dry = Enumerable.Range(0, Voice.Samples).Select(i => (short)(490 * Math.Sin(.1 * i))).ToArray();
        dry.CopyTo(frame, 0);
        processor.Process(frame, false, false);
        Check(frame.SequenceEqual(dry));
        for (int i = 0; i < 20; i++)
        {
            dry.CopyTo(frame, 0);
            processor.Process(frame, false, true);
        }
        Check(frame.Max() > dry.Max() * 2);
        processor.Reset();
        var tone = new Sound.TestTone();
        var bytes = new byte[Voice.Samples * 2];
        tone.Read(bytes, 0, bytes.Length);
        Check(bytes.Any(b => b != 0));
        for (int i = 0; i < 45; i++) tone.Read(bytes, 0, bytes.Length);
        Check(bytes.All(b => b == 0));
        Check(new Preferences().KeyName == "Ё");
        Array.Clear(frame, 0, frame.Length);
        var silence = new Silence();
        for (int i = 0; i < 25; i++) Check(silence.Keep(frame));
        Check(!silence.Keep(frame));
        frame[15] = -9;
        Check(silence.Keep(frame));
        for (int i = 0; i < 250; i++) Check(silence.Keep(dry));
        using var encoder = Silence.CreateEncoder();
        var opus = new byte[400];
        var floor = new Random(173);
        int packets = 0, payload = 0;
        for (int i = 0; i < 250; i++)
        {
            for (int j = 0; j < frame.Length; j++) frame[j] = (short)floor.Next(-30, 31);
            int length = silence.Encode(encoder, frame, opus);
            if (length > 0) packets++;
            payload += length;
        }
        Console.Error.WriteLine($"Quiet background: {packets}/250 packets, {payload} Opus bytes");
        Check(packets < 125);
        Array.Clear(frame, 0, frame.Length);
        for (int i = 0; i < 25; i++) silence.Encode(encoder, frame, opus);
        for (int i = 0; i < 250; i++) Check(silence.Encode(encoder, frame, opus) == 0);
        for (int i = 0; i < 100; i++) Check(silence.Encode(encoder, dry, opus) > 0);
        var random = new Random(347);
        double before = 0, after = 0;
        for (int i = 0; i < 70; i++)
        {
            for (int j = 0; j < frame.Length; j++)
            {
                frame[j] = (short)random.Next(-900, 901);
                if (i >= 30) before += frame[j] * frame[j];
            }
            processor.Process(frame);
            if (i >= 30) foreach (var s in frame) after += s * s;
        }
        Check(after < before * 0.25);
        for (int i = 0; i < 8; i++)
        {
            for (int j = 0; j < frame.Length; j++) frame[j] = (short)(32767 * Math.Sin(j * Math.PI / 48));
            processor.Process(frame);
            Check(frame.All(s => Math.Abs((int)s) <= MicrophoneProcessor.PeakLimit));
        }
        processor.Reset();
        Array.Clear(frame, 0, frame.Length);
        processor.Process(frame);
        Check(frame.All(s => s == 0));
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
