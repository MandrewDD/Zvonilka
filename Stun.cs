using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Linq;
using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;
using System.Threading;
using System.Threading.Tasks;

namespace Zvonilka;

// Binding only (RFC 8489). Keep the exact UDP socket that produced the mapping.
internal sealed class Stun
{
    private readonly IPEndPoint server;
    private readonly byte[] request = { 0, 1, 0, 0, 0x21, 0x12, 0xa4, 0x42, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0 };
    internal Stun(IPEndPoint server)
    {
        this.server = server;
        using var rng = RandomNumberGenerator.Create();
        rng.GetBytes(request, 8, 12);
    }

    public void Send(Socket socket)
    {
        try { socket.SendTo(request, server); }
        catch (SocketException) { }
    }

    private static int Word(byte[] b, int i) => (b[i] << 8) | b[i + 1];

    internal IPEndPoint? Read(byte[] b, int length, EndPoint from)
    {
        if (!server.Equals(from) || length < 20 || Word(b, 0) != 0x101 ||
            Word(b, 2) != length - 20 || (length & 3) != 0) return null;
        for (int i = 4; i < 20; i++) if (b[i] != request[i]) return null;
        for (int i = 20; i + 4 <= length;)
        {
            int type = Word(b, i), size = Word(b, i + 2);
            i += 4;
            if (i + size > length) return null;
            if (type == 0x20 && size == 8 && b[i + 1] == 1)
            {
                int port = Word(b, i + 2) ^ 0x2112;
                var ip = new byte[4];
                for (int j = 0; j < 4; j++) ip[j] = (byte)(b[i + 4 + j] ^ request[4 + j]);
                var address = new IPAddress(ip);
                if (port > 0 && Invitation.IsPublic(address)) return new IPEndPoint(address, port);
            }
            i += (size + 3) & ~3;
        }
        return null;
    }

    private static async Task<Stun?> ResolveAsync(string name, int port)
    {
        try
        {
            var ips = await Dns.GetHostAddressesAsync(name).ConfigureAwait(false);
            var ip = ips.FirstOrDefault(a => a.AddressFamily == AddressFamily.InterNetwork && Invitation.IsPublic(a));
            if (ip != null) return new Stun(new IPEndPoint(ip, port));
        }
        catch (SocketException) { }
        return null;
    }

    public static (Stun?, IPEndPoint?) Discover(Socket socket, CancellationToken token)
        => Query(socket, token, false);

    internal static void CompareMappings(CancellationToken token)
    {
        using var socket = new Socket(AddressFamily.InterNetwork, SocketType.Dgram, ProtocolType.Udp);
        socket.Bind(new IPEndPoint(IPAddress.Any, 0));
        Query(socket, token, true);
    }

    private static (Stun?, IPEndPoint?) Query(Socket socket, CancellationToken token, bool compare)
    {
        var pending = new[] { ResolveAsync("stun.cloudflare.com", 3478), ResolveAsync("stun.l.google.com", 19302) };
        var queries = new List<Stun>();
        var answers = compare ? new Dictionary<Stun, IPEndPoint>() : null;
        var data = new byte[2048];
        var clock = Stopwatch.StartNew();
        long retry = 450;
        while (clock.ElapsedMilliseconds < 2800)
        {
            token.ThrowIfCancellationRequested();
            foreach (var lookup in pending)
                if (lookup.Status == TaskStatus.RanToCompletion && lookup.Result is Stun query && !queries.Contains(query))
                {
                    queries.Add(query);
                    query.Send(socket);
                }
            if (clock.ElapsedMilliseconds >= retry)
            {
                foreach (var q in queries) q.Send(socket);
                retry += 1000;
            }
            if (!socket.Poll(60000, SelectMode.SelectRead)) continue;
            EndPoint from = new IPEndPoint(IPAddress.Any, 0);
            int n;
            try { n = socket.ReceiveFrom(data, ref from); }
            catch (SocketException) { continue; }
            foreach (var q in queries)
            {
                if (q.Read(data, n, from) is not IPEndPoint endpoint) continue;
                if (answers == null) return (q, endpoint);
                if (answers.ContainsKey(q)) break;
                answers.Add(q, endpoint);
                NetworkLog.Add($"stun {(q.server.Port == 3478 ? "cloudflare" : "google")} reply {clock.ElapsedMilliseconds}ms");
                if (answers.Count == 2)
                {
                    var first = answers.Values.First();
                    NetworkLog.Add($"stun same-socket sameIP={first.Address.Equals(endpoint.Address)} samePort={first.Port == endpoint.Port}");
                    if (!first.Equals(endpoint)) NetworkLog.Add("Два сервера STUN увидели разные внешние адреса или порты одного сокета.");
                    return (q, endpoint);
                }
            }
        }
        if (compare) NetworkLog.Add($"stun dns={queries.Count}/2 replies={answers!.Count}/2 — недостаточно ответов для сравнения портов.");
        return (null, null);
    }
}
