using System;
using System.Collections.Concurrent;
using System.IO;
using System.Linq;
using System.Net;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using System.Threading.Tasks;
using Org.BouncyCastle.Tls;

namespace Zvonilka;

// One RFC 8445 agent per peer. The selected pair carries the existing DTLS
// transport, including the room proof and Opus frames. No audio in signalling.
internal sealed class IceTransport : DatagramTransport, IDisposable
{
    private const string Library = "zvice.dll";
    private const CallingConvention C = CallingConvention.Cdecl;
    [UnmanagedFunctionPointer(C)] private delegate void ReceiveCallback(IntPtr agent, IntPtr data, UIntPtr length, IntPtr user);
    [UnmanagedFunctionPointer(C)] private delegate void GatherCallback(IntPtr agent, IntPtr user);
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Ansi)]
    private struct Config
    {
        internal int Mode;
        internal string? Stun;
        internal ushort Port;
        internal IntPtr TurnServers;
        internal int TurnCount;
        internal IntPtr Bind;
        internal ushort Begin, End;
        internal IntPtr State, Candidate, Gathered, Receive, User;
    }

    [DllImport(Library, CallingConvention=C)] private static extern void juice_set_log_level(int level);
    [DllImport(Library, CallingConvention=C)] private static extern IntPtr juice_create(ref Config config);
    [DllImport(Library, CallingConvention=C)] private static extern void juice_destroy(IntPtr agent);
    [DllImport(Library, CallingConvention=C)] private static extern int juice_gather_candidates(IntPtr agent);
    [DllImport(Library, CallingConvention=C)] private static extern int juice_get_local_description(IntPtr agent, StringBuilder text, UIntPtr length);
    [DllImport(Library, CallingConvention=C)] private static extern int juice_set_remote_description(IntPtr agent, string text);
    [DllImport(Library, CallingConvention=C)] private static extern int juice_get_state(IntPtr agent);
    [DllImport(Library, CallingConvention=C)] private static extern int juice_get_selected_candidates(IntPtr agent, StringBuilder local, UIntPtr localSize, StringBuilder remote, UIntPtr remoteSize);
    [DllImport(Library, CallingConvention=C)] private static extern int juice_send(IntPtr agent, byte[] bytes, UIntPtr length);

    private readonly BlockingCollection<byte[]> packets = new(64);
    private readonly TaskCompletionSource<bool> gathered = new(TaskCreationOptions.RunContinuationsAsynchronously);
    private readonly ReceiveCallback receive;
    private readonly GatherCallback complete;
    private readonly object gate = new();
    private IntPtr handle;
    private readonly int number = NetworkLog.Next();

    static IceTransport() => juice_set_log_level(6);

    internal IceTransport()
    {
        receive = ReceivePacket;
        complete = (_, _) => gathered.TrySetResult(true);
        var config = new Config
        {
            Stun = "stun.cloudflare.com", Port = 3478,
            Receive = Marshal.GetFunctionPointerForDelegate(receive),
            Gathered = Marshal.GetFunctionPointerForDelegate(complete)
        };
        handle = juice_create(ref config);
        if (handle == IntPtr.Zero) throw new IOException("ICE init");
    }

    private void ReceivePacket(IntPtr agent, IntPtr data, UIntPtr length, IntPtr user)
    {
        ulong size = length.ToUInt64();
        if (size < 13 || size > 1472 || Marshal.ReadByte(data) is < 20 or > 25) return;
        var bytes = new byte[(int)size];
        Marshal.Copy(data, bytes, 0, bytes.Length);
        try { packets.TryAdd(bytes); } catch (InvalidOperationException) { }
    }

    private IntPtr Agent => handle != IntPtr.Zero ? handle : throw new ObjectDisposedException(nameof(IceTransport));
    private static void Check(int result)
    {
        if (result != 0) throw new IOException("ICE agent error");
    }

    // Compact, one datagram per side. Never feed a hostname or unbounded
    // peer-supplied SDP to the native parser. Only this app's UDP profile is valid.
    internal static string Description(string sdp)
    {
        if (sdp.Length > 4096 || sdp.Any(ch => ch > 126 || ch < 32 && ch != '\r' && ch != '\n'))
            throw new InvalidDataException();
        var fields = sdp.Split(new[] { "\r\n" }, StringSplitOptions.RemoveEmptyEntries);
        if (fields.Length < 3 || !Regex.IsMatch(fields[0], @"\Aa=ice-ufrag:[A-Za-z0-9+/]{4}\z") ||
            !Regex.IsMatch(fields[1], @"\Aa=ice-pwd:[A-Za-z0-9+/]{22}\z")) throw new InvalidDataException();
        var result = new StringBuilder().Append(fields[0]).Append("\r\n").Append(fields[1]).Append("\r\n");
        int count = 0;
        foreach (var field in fields.Skip(2).OrderByDescending(f => f.Contains(" typ srflx")))
        {
            if (field == "a=end-of-candidates" || field.StartsWith("a=ice-options:", StringComparison.Ordinal)) continue;
            var parts = field.Split(' ');
            if (parts.Length < 8 || !Regex.IsMatch(parts[0], @"\Aa=candidate:[0-9]{1,10}\z") ||
                parts[1] != "1" || parts[2] != "UDP" || !uint.TryParse(parts[3], out var priority) ||
                !IPAddress.TryParse(parts[4], out var address) || !Invitation.ValidAddress(address) ||
                !ushort.TryParse(parts[5], out var port) || port < 1024 || parts[6] != "typ" ||
                parts[7] is not ("host" or "srflx")) continue;
            string line = $"{parts[0]} 1 UDP {priority} {address} {port} typ {parts[7]}\r\n";
            if (count >= 12 || result.Length + line.Length > 1120) break;
            result.Append(line);
            count++;
        }
        if (count == 0) throw new InvalidDataException();
        return result.Append("a=end-of-candidates\r\na=ice-options:ice2\r\n").ToString();
    }

    internal async Task<string> Gather(CancellationToken token)
    {
        lock (gate) Check(juice_gather_candidates(Agent));
        await Task.WhenAny(gathered.Task, Task.Delay(850, token)).ConfigureAwait(false);
        token.ThrowIfCancellationRequested();
        var buffer = new StringBuilder(4096);
        lock (gate) Check(juice_get_local_description(Agent, buffer, (UIntPtr)4096));
        string text = Description(buffer.ToString());
        LogCandidates("local", text);
        return text;
    }

    private void LogCandidates(string side, string text)
    {
        var lines = text.Split('\n').Where(x => x.StartsWith("a=candidate:", StringComparison.Ordinal)).ToArray();
        NetworkLog.Add($"ice#{number} {side} total={lines.Length} ipv6={lines.Count(x => x.Split(' ')[4].Contains(":"))} srflx={lines.Count(x => x.Contains(" typ srflx"))}");
    }

    internal void SetRemote(string text)
    {
        string clean = Description(text);
        lock (gate) Check(juice_set_remote_description(Agent, clean));
        LogCandidates("remote", clean);
    }

    internal async Task WaitPair(CancellationToken token)
    {
        for (;;)
        {
            token.ThrowIfCancellationRequested();
            int state;
            lock (gate) state = juice_get_state(Agent);
            if (state == 5) throw new IOException("ICE checks failed");
            if (state == 4) break; // nominated, not just a tentative valid pair
            await Task.Delay(25, token).ConfigureAwait(false);
        }
        var local = new StringBuilder(256);
        var remote = new StringBuilder(256);
        lock (gate) Check(juice_get_selected_candidates(Agent, local, (UIntPtr)256, remote, (UIntPtr)256));
        string Kind(string s) => s.Contains(" typ srflx") ? "srflx" : s.Contains(" typ prflx") ? "prflx" : "host";
        NetworkLog.Add($"ice#{number} nominated {Kind(local.ToString())}/{Kind(remote.ToString())}");
    }

    public int GetReceiveLimit() => 1472;
    public int GetSendLimit() => 1400;
    public void Send(byte[] data, int offset, int count)
    {
        if (offset != 0)
        {
            var sliced = new byte[count];
            Buffer.BlockCopy(data, offset, sliced, 0, count);
            data = sliced;
        }
        lock (gate) Check(juice_send(Agent, data, (UIntPtr)count));
    }
    public int Receive(byte[] data, int offset, int count, int waitMillis)
    {
        if (!packets.TryTake(out var packet, waitMillis == 0 ? Timeout.Infinite : waitMillis))
        {
            if (packets.IsCompleted) throw new EndOfStreamException();
            return -1;
        }
        if (packet.Length > count) throw new InvalidDataException();
        Buffer.BlockCopy(packet, 0, data, offset, packet.Length);
        return packet.Length;
    }
    internal void Interrupt() => packets.CompleteAdding();
    public void Close()
    {
        IntPtr old;
        lock (gate) { old = handle; handle = IntPtr.Zero; }
        if (old == IntPtr.Zero) return;
        packets.CompleteAdding();
        juice_destroy(old);
        GC.KeepAlive(receive);
        GC.KeepAlive(complete);
    }
    public void Dispose() => Close();
}
