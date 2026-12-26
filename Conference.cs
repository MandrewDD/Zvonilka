using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Net;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using Concentus;
using NAudio.Wave;

namespace Zvonilka;

internal sealed class Participant : IDisposable
{
    internal readonly Guid Id;
    internal readonly string Name;
    internal volatile bool Muted;
    internal volatile int Volume = 100;
    internal volatile RouteInfo Channel = RouteInfo.Unknown;
    internal readonly VoiceMeter Meter = new();
    private IOpusDecoder? decoder;
    private readonly short[] samples = new short[Voice.Samples];
    private readonly byte[] bytes = new byte[Voice.Samples * 2];
    internal readonly BufferedWaveProvider Audio = new(Mix.Format) { BufferDuration = TimeSpan.FromMilliseconds(220), DiscardOnBufferOverflow = true };
    private bool disposed;

    internal Participant(Guid id, string name) { Id = id; Name = Clean(name); }
    public static string Clean(string text)
    {
        var name = new string(text.Where(c => !char.IsControl(c) && !char.IsSurrogate(c) &&
            char.GetUnicodeCategory(c) != System.Globalization.UnicodeCategory.Format).Take(24).ToArray()).Trim();
        return name.Length == 0 ? "Ноу нейм" : name;
    }
    internal void Play(byte[] data, int offset, int size)
    {
        lock (samples)
        {
            if (disposed) return;
            decoder ??= OpusCodecFactory.CreateDecoder(Voice.Rate, 1);
            if (decoder.Decode(data.AsSpan(offset, size), samples, Voice.Samples, false) != Voice.Samples)
                throw new InvalidDataException();
            Muted = false;
            Meter.Update(samples, Environment.TickCount);
            Buffer.BlockCopy(samples, 0, bytes, 0, bytes.Length);
            if (Audio.BufferedBytes > bytes.Length * 6) Audio.ClearBuffer();
            Audio.AddSamples(bytes, 0, bytes.Length);
        }
    }
    public void Dispose()
    {
        lock (samples) { disposed = true; decoder?.Dispose(); decoder = null; }
    }
}

internal sealed class Mix : IWaveProvider
{
    internal static readonly WaveFormat Format = new(Voice.Rate, 16, 1);
    public WaveFormat WaveFormat => Format;
    private readonly Conference room;
    internal volatile int LastRead = Environment.TickCount;
    private int[] sum = Array.Empty<int>();
    private byte[] scratch = Array.Empty<byte>();
    public Mix(Conference room) => this.room = room;
    public int Read(byte[] buffer, int offset, int count)
    {
        LastRead = Environment.TickCount;
        if (scratch.Length < count) { scratch = new byte[count]; sum = new int[count / 2]; }
        Array.Clear(sum, 0, count / 2);
        foreach (var p in room.People)
        {
            if (p == room.Me) continue;
            p.Audio.Read(scratch, 0, count);
            int gain = room.Deafened ? 0 : p.Volume;
            if (gain == 0) continue;
            for (int i = 0; i < count / 2; i++)
                sum[i] += (short)(scratch[2 * i] | scratch[2 * i + 1] << 8) * gain / 100;
        }
        bool signal = false;
        for (int i = 0; i < count / 2; i++)
        {
            int value = Math.Min(32767, Math.Max(-32768, sum[i]));
            if (value > 180 || value < -180) signal = true;
            buffer[offset + 2 * i] = (byte)value;
            buffer[offset + 2 * i + 1] = (byte)(value >> 8);
        }
        if (signal) Interlocked.Increment(ref room.OutputSignal);
        return count;
    }
}

// Message boundaries are independent of the underlying TCP/DTLS transport.
internal sealed partial class PeerPipe : IDisposable
{
    private readonly IVoiceLink link;
    internal readonly Participant User;
    private readonly BlockingCollection<byte[]> messages = new(48);
    private int stopped;
    public string Protocol => Through != null ? "Peer Relay · DTLS" : ActivePath?.Protocol ?? link.Protocol;
    internal PeerPipe(IVoiceLink link, Participant user) { this.link = link; User = user; }
    internal static void SendOne(IVoiceLink link, byte[] message)
    {
        var frame = new byte[message.Length + 2];
        frame[0] = (byte)(message.Length >> 8);
        frame[1] = (byte)message.Length;
        Buffer.BlockCopy(message, 0, frame, 2, message.Length);
        link.Send(frame, frame.Length);
    }
    internal static byte[] ReadOne(IVoiceLink link)
    {
        byte[] frame = new byte[1300];
        int n = link.Receive(frame);
        if (n < 1) throw new InvalidDataException();
        Array.Resize(ref frame, n);
        return frame;
    }
    internal void Post(byte[] message)
    {
        if (stopped != 0) return;
        if (message[0] == Conference.Speech && ActivePath is PeerPipe media && !media.End.IsCancellationRequested)
        {
            media.Post(message);
            return;
        }
        try { messages.TryAdd(message); } catch (InvalidOperationException) { }
    }
    private void Writer()
    {
        // Batch up to 40 ms over WSS to cut request usage. Direct calls send immediately.
        var packet = new byte[Through == null ? 1300 : 1040];
        bool relay = link.Protocol.StartsWith("Cloudflare", StringComparison.Ordinal);
        try
        {
            foreach (var first in messages.GetConsumingEnumerable())
            {
                int pos = 2;
                void Flush()
                {
                    packet[0] = (byte)((pos - 2) >> 8);
                    packet[1] = (byte)(pos - 2);
                    link.Send(packet, pos);
                    pos = 2;
                }
                void Add(byte[] msg)
                {
                    if (pos + msg.Length + 2 > packet.Length) Flush();
                    packet[pos++] = (byte)(msg.Length >> 8);
                    packet[pos++] = (byte)msg.Length;
                    Buffer.BlockCopy(msg, 0, packet, pos, msg.Length);
                    pos += msg.Length;
                }
                Add(first);
                if (relay && first[0] == Conference.Speech) Thread.Sleep(24);
                while (messages.TryTake(out var next)) Add(next);
                Flush();
            }
        }
        catch (Exception ex) { NetworkLog.Add($"{Protocol} writer {NetworkLog.Error(ex)}"); Abort(); }
    }
    internal void Run(Action<byte[], int, int> handle, CancellationToken token)
    {
        using var stop = token.Register(Abort);
        var writer = Task.Factory.StartNew(Writer, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);
        try
        {
            var packet = new byte[1300];
            while (!token.IsCancellationRequested)
            {
                int n = link.Receive(packet);
                if (n < 3) throw new InvalidDataException();
                for (int i = 0; i < n;)
                {
                    if (i + 2 > n) throw new InvalidDataException();
                    int length = packet[i] * 256 + packet[i + 1];
                    i += 2;
                    if (length < 1 || length > n - i) throw new InvalidDataException();
                    handle(packet, i, length);
                    i += length;
                }
            }
        }
        finally { Abort(); writer.Wait(3200); }
    }
    internal void Abort()
    {
        if (Interlocked.Exchange(ref stopped, 1) != 0) return;
        messages.CompleteAdding();
        lifetime.Cancel();
        try { link.Abort(); } catch (Exception) { }
    }
    public void Dispose() => Abort();
}

internal sealed partial class Conference : IDisposable
{
    internal const int Capacity = 6;
    internal const byte Speech = 5;
    private const byte Hello = 1, Proof = 2, Members = 3, Mute = 4, Full = 6, Closed = 7;
    private readonly object gate = new();
    private volatile PeerPipe[] links = Array.Empty<PeerPipe>();
    internal volatile Participant[] People;
    internal readonly Participant Me;
    internal readonly bool Hosting;
    internal volatile Offer? Invite;
    internal volatile string Status = "Подключение…";
    internal volatile string HostName = "";
    internal volatile bool Deafened;
    internal volatile bool Connected;
    internal volatile bool Ended;
    internal int Waiting, TcpPort;
    internal volatile int Reconnects;
    // Session counters only. No samples, names or network addresses are logged.
    internal int Captured, InputSignal, Encoded, Received, OutputSignal;
    internal string AudioStats =>
        $"Микрофон: {Captured} · с сигналом: {InputSignal}\n" +
        $"Закодировано: {Encoded} · получено: {Received}\n" +
        $"Выход с сигналом: {OutputSignal} · переподключений: {Reconnects}";
    internal bool HasListeners => Connected && links.Length > 0;
    internal bool ViaRelay => links.Any(p => p.Protocol.StartsWith("Cloudflare", StringComparison.Ordinal));
    internal bool ViaTurn => links.Any(p => p.Protocol.StartsWith("TURN ", StringComparison.Ordinal));
    internal string Routes => string.Join(", ", links.Select(p => p.Protocol).Distinct());
    internal string Route => links.FirstOrDefault()?.Protocol ?? "offline";
    private bool disposed;
    private int handshakes;
    private readonly Dictionary<Guid, int> volumes = new();

    internal Conference(string name, bool hosting)
    {
        Hosting = hosting;
        Me = new Participant(Guid.NewGuid(), name) { Muted = true };
        People = new[] { Me };
        if (hosting) { Me.Channel = RouteInfo.Host; HostName = Me.Name; Connected = true; }
    }
    internal void SendAudio(byte[] data, int count)
    {
        if (Me.Muted || !HasListeners) return;
        Interlocked.Increment(ref Encoded);
        byte[] msg = new byte[17 + count];
        msg[0] = Speech;
        Me.Id.ToByteArray().CopyTo(msg, 1);
        Buffer.BlockCopy(data, 0, msg, 17, count);
        foreach (var link in links) link.Post(msg);
    }
    internal void SetMuted(bool mute)
    {
        if (Me.Muted == mute) return;
        Me.Muted = mute;
        Announce();
    }
    private void Announce()
    {
        var peers = links;
        if (peers.Length == 0) return;
        byte[] message;
        if (Hosting)
        {
            var roster = new[] { Me }.Concat(peers.Select(p => p.User)).ToArray();
            using var ms = new MemoryStream();
            using var w = new BinaryWriter(ms);
            w.Write(Members);
            w.Write((byte)roster.Length);
            foreach (var person in roster)
            {
                w.Write(person.Id.ToByteArray());
                w.Write(person.Muted);
                var name = Encoding.UTF8.GetBytes(person.Name);
                w.Write((byte)name.Length);
                w.Write(name);
            }
            WriteRoutes(w, peers);
            foreach (var peer in peers)
            {
                // A private session token binds a new media path to this connection.
                long pos = ms.Position;
                w.Write(peer.Session.ToByteArray());
                w.Write((byte)(internet ? 1 : 0)); // ICE signalling over the existing link
                peer.Post(ms.ToArray());
                ms.SetLength(pos);
            }
            return;
        }
        else message = new byte[] { Mute, (byte)(Me.Muted ? 1 : 0) };
        foreach (var link in peers) link.Post(message);
    }
    private async Task Heartbeat(CancellationToken token)
    {
        while (!token.IsCancellationRequested)
        {
            Announce();
            // Changes are announced immediately. Keep idle peers alive through packet loss.
            await Task.Delay(2000, token);
        }
    }
    internal async Task Run(Offer? offer, bool online, CancellationToken token, IPAddress? bind = null,
        int port = Invitation.Port, bool skipTcp = false, bool relayOnly = false, bool testing = false)
    {
        using var lifetime = CancellationTokenSource.CreateLinkedTokenSource(token);
        localTest = testing;
        internet = online;
        _ = Heartbeat(lifetime.Token);
        try
        {
            if (offer == null)
            {
                await GroupNetwork.Host(this, online, lifetime.Token, bind, port, testing && relayOnly);
                return;
            }
            Invite = offer;
            var offline = Stopwatch.StartNew();
            int failures = 0;
            bool preferTls = false, skipTurn = false, skipDirectOnce = false;
            while (!token.IsCancellationRequested && !Ended)
            {
                try
                {
                    // Only a failed greeting over a direct link warrants one
                    // cloud-only attempt. An established call always retries ICE.
                    bool cloudOnly = relayOnly || TestStartViaCloud || skipDirectOnce;
                    skipDirectOnce = false;
                    using var link = await GroupNetwork.Connect(offer, online, token, port, skipTcp,
                        cloudOnly, testing, preferTls, skipTurn);
                    if (token.IsCancellationRequested) return;
                    skipDirectOnce = online && !PeerPipe.IsCloud(link.Protocol);
                    using var abort = token.Register(link.Abort);
                    byte[] challenge = Guid.NewGuid().ToByteArray();
                    var hello = new[] { Hello }.Concat(Me.Id.ToByteArray()).Concat(challenge)
                        .Concat(Encoding.UTF8.GetBytes(Me.Name)).ToArray();
                    PeerPipe.SendOne(link, hello);
                    var proof = PeerPipe.ReadOne(link);
                    if (proof[0] == Full) { Status = "Комната заполнена. Максимум 6 участников."; Ended = true; return; }
                    Verify(offer, challenge, proof);
                    skipDirectOnce = false;
                    using var pipe = new PeerPipe(link, Me);
                    links = new[] { pipe };
                    Connected = true;
                    NetworkLog.Add("guest ready " + link.Protocol);
                    Status = "Получаем список участников…";
                    Announce();
                    if (online && !relayOnly && !TurnRoute.PreferTurn && pipe.Cloud)
                        _ = Optimize(pipe, offer, port, skipTcp);
                    pipe.Run((b, o, n) => Handle(pipe, b, o, n), token);
                }
                catch (Exception error) when (!token.IsCancellationRequested && !Ended)
                {
                    NetworkLog.Add($"guest {Route} {NetworkLog.Error(error)} reconnects={Reconnects} txAudio={Encoded} rxAudio={Received} output={OutputSignal}");
                    if (testing) Console.Error.WriteLine($"Guest {Me.Name} {Route} failed: {error.GetType().Name} ({error.InnerException?.GetType().Name})");
                    if (Connected)
                    {
                        offline.Restart();
                        Reconnects++;
                        preferTls = Route.StartsWith("TURN UDP", StringComparison.Ordinal);
                        skipTurn = Route.StartsWith("TURN TLS", StringComparison.Ordinal);
                        failures = 0;
                    }
                    else { skipTurn = false; preferTls = false; failures++; }
                    Connected = false;
                    links = Array.Empty<PeerPipe>();
                    if (offline.Elapsed.TotalSeconds > 55)
                    {
                        Status = "Не удалось подключиться. Проверьте сеть и попросите актуальную ссылку.";
                        Ended = true; return;
                    }
                    Status = Reconnects == 0 ? "Подключение…" : "Восстанавливаем связь…";
                    await Task.Delay(Math.Min(4000, Math.Max(1, failures) * 650), token);
                }
                finally { Connected = false; links = Array.Empty<PeerPipe>(); }
            }
        }
        catch (Exception) when (token.IsCancellationRequested || Ended) { }
        finally { lifetime.Cancel(); Connected = false; }
    }

    private static void Verify(Offer offer, byte[] challenge, byte[] proof)
    {
        if (proof.Length < 100 || proof[0] != Proof) throw new InvalidDataException();
        var der = proof.Skip(1).Take(proof.Length - 65).ToArray();
        if (!Invitation.Fingerprint(der).SequenceEqual(offer.Tcp.Pin)) throw new InvalidDataException();
        using var certificate = new X509Certificate2(der);
        using var key = certificate.GetECDsaPublicKey();
        if (!key.VerifyData(challenge, proof.Skip(proof.Length - 64).ToArray(), HashAlgorithmName.SHA256))
            throw new InvalidDataException();
    }
    internal void Accept(IVoiceLink link, Room room, CancellationToken token)
    {
        if (token.IsCancellationRequested || Interlocked.Increment(ref handshakes) > 16)
        {
            if (!token.IsCancellationRequested) Interlocked.Decrement(ref handshakes);
            link.Dispose(); return;
        }
        _ = Task.Run(() =>
        {
            PeerPipe? pipe = null;
            using (link)
                try
                {
                    try
                    {
                        using var stop = token.Register(link.Abort);
                        byte[] hello = PeerPipe.ReadOne(link);
                        if (hello[0] == Upgrade)
                        {
                            AcceptUpgrade(hello, link, room, token);
                            return;
                        }
                        if (hello.Length < 34 || hello.Length > 105 || hello[0] != Hello) throw new InvalidDataException();
                        Guid id = ReadId(hello, 1);
                        if (id == Me.Id) throw new InvalidDataException();
                        var user = new Participant(id, Encoding.UTF8.GetString(hello, 33, hello.Length - 33)) { Muted = true };
                        pipe = new PeerPipe(link, user);
                        byte[] answer = new[] { Proof }.Concat(room.Prove(hello.Skip(17).Take(16).ToArray())).ToArray();
                        PeerPipe? previous;
                        lock (gate)
                        {
                            if (disposed || token.IsCancellationRequested) return;
                            previous = links.FirstOrDefault(p => p.User.Id == id);
                            if (previous == null && links.Length >= Capacity - 1)
                            {
                                PeerPipe.SendOne(link, new[] { Full });
                                return;
                            }
                            if (volumes.TryGetValue(id, out var gain)) user.Volume = gain;
                            if (previous != null) user.Volume = previous.User.Volume;
                            PeerPipe.SendOne(link, answer);
                            links = links.Where(p => p != previous).Append(pipe).ToArray();
                            People = new[] { Me }.Concat(links.Select(p => p.User)).ToArray();
                        }
                        previous?.Abort();
                        NetworkLog.Add("host accepted " + link.Protocol);
                        Announce();
                    }
                    finally { Interlocked.Decrement(ref handshakes); }
                    pipe.Run((b, o, n) => Handle(pipe, b, o, n), token);
                }
                catch (Exception ex) { NetworkLog.Add($"host {link.Protocol} {NetworkLog.Error(ex)} txAudio={Encoded} rxAudio={Received}"); }
                finally
                {
                    if (pipe != null)
                    {
                        lock (gate)
                        {
                            if (links.Contains(pipe))
                            {
                                Remember(pipe.User);
                                links = links.Where(p => p != pipe).ToArray();
                                People = People.Where(p => p != pipe.User).ToArray();
                                Announce();
                            }
                        }
                        pipe.Dispose();
                        pipe.User.Dispose();
                    }
                }
        });
    }

    private void Remember(Participant person)
    {
        if (volumes.Count > 128) volumes.Clear();
        volumes[person.Id] = person.Volume;
    }
    private static Guid ReadId(byte[] data, int offset)
    {
        var bytes = new byte[16];
        Buffer.BlockCopy(data, offset, bytes, 0, 16);
        return new Guid(bytes);
    }
    private void Handle(PeerPipe source, byte[] data, int off, int n)
    {
        byte kind = data[off];
        if (kind == Speech && n > 17 && n <= 420)
        {
            var id = ReadId(data, off + 1);
            if (Hosting && id != source.User.Id) throw new InvalidDataException();
            if (id == Me.Id) return;
            Participant? who = null;
            foreach (var person in People) if (person.Id == id) { who = person; break; }
            if (who == null) return;
            who.Play(data, off + 17, n - 17);
            Interlocked.Increment(ref Received);
            var peers = links;
            if (Hosting && peers.Length > 1)
            {
                var msg = new byte[n];
                Buffer.BlockCopy(data, off, msg, 0, n);
                foreach (var peer in peers) if (peer != source) peer.Post(msg);
            }
        }
        else if (Hosting && kind == Mute && n == 2)
        {
            bool muted = data[off + 1] != 0;
            if (source.User.Muted != muted) { source.User.Muted = muted; Announce(); }
        }
        else if (!Hosting && kind == Members)
        {
            using var ms = new MemoryStream(data, off, n, false);
            using var r = new BinaryReader(ms);
            r.ReadByte();
            int count = r.ReadByte();
            if (count < 2 || count > Capacity) throw new InvalidDataException();
            var old = People;
            var next = new Participant[count];
            for (int i = 0; i < count; i++)
            {
                var id = new Guid(r.ReadBytes(16));
                bool muted = r.ReadBoolean();
                int length = r.ReadByte();
                if (length > 72 || length > ms.Length - ms.Position) throw new InvalidDataException();
                string name = Encoding.UTF8.GetString(r.ReadBytes(length));
                var person = old.FirstOrDefault(p => p.Id == id);
                if (person == null)
                {
                    person = new Participant(id, name);
                    if (volumes.TryGetValue(id, out var volume)) person.Volume = volume;
                }
                if (person != Me) person.Muted = muted;
                next[i] = person;
            }
            if (next[0] == Me || !next.Contains(Me) || next.Distinct().Count() != count) throw new InvalidDataException();
            ReadRoutes(r, next, source);
            HostName = next[0].Name;
            Status = "";
            if (!old.SequenceEqual(next))
            {
                People = next;
                foreach (var left in old.Except(next)) { Remember(left); left.Dispose(); }
            }
        }
        else if (kind == Closed && !Hosting)
        {
            Status = "Создатель закрыл комнату."; Ended = true;
            throw new EndOfStreamException();
        }
        else if (kind == IceSignal) HandleIce(source, data, off, n);
        else if (!RouteControl(source, data, off, n)) throw new InvalidDataException();
    }
    internal void DisconnectForTest() { foreach (var link in links) link.Abort(); }
    internal void DropMediaForTest() { foreach (var link in links) link.ActivePath?.Abort(); }
    internal async Task Leave()
    {
        Me.Muted = true;
        if (Hosting && links.Length > 0)
        {
            foreach (var link in links) link.Post(new[] { Closed });
            await Task.Delay(150);
        }
    }
    public void Dispose()
    {
        lock (gate) { disposed = true; }
        foreach (var p in links) p.Abort();
        foreach (var person in People) person.Dispose();
    }
}
