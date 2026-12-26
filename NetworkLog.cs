using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Linq;
using System.Net;
using System.Net.Sockets;
using System.Net.WebSockets;
using System.Threading;

namespace Zvonilka;

// One bounded report per call, kept only in memory. Never include exception
// messages, URIs, device names, identifiers from the wire or user input.
internal static class NetworkLog
{
    private static readonly Queue<string> lines = new();
    private static readonly Stopwatch clock = new();
    private static int counter;
    internal static int Next() => Interlocked.Increment(ref counter);

    internal static void Start(string kind)
    {
        lock (lines)
        {
            lines.Clear();
            clock.Restart();
            Add($"Zvonilka {Updater.Current} {kind}");
        }
    }

    internal static void Add(string text)
    {
        lock (lines)
        {
            if (lines.Count >= 360) lines.Dequeue();
            lines.Enqueue($"{clock.ElapsedMilliseconds,7} ms  {text}");
        }
    }

    internal static string Report()
    {
        lock (lines) return string.Join(Environment.NewLine, lines);
    }

    internal static string Address(IPAddress ip)
    {
        if (IPAddress.IsLoopback(ip)) return "loopback";
        var bytes = ip.GetAddressBytes();
        if (bytes.Length == 4 && bytes[0] == 100 && bytes[1] is >= 64 and <= 127) return "shared-v4";
        return (Invitation.IsPublic(ip) ? "public" : "local") + (bytes.Length == 4 ? "-v4" : "-v6");
    }

    internal static string Addresses(IEnumerable<IPAddress> list) => string.Join(",", list.Select(Address));

    internal static string Error(Exception error)
    {
        for (Exception? e = error; e != null; e = e.InnerException)
        {
            if (e is WebException { Response: HttpWebResponse response }) return $"HTTP-{(int)response.StatusCode}";
            if (e is SocketException socket) return $"socket-{socket.SocketErrorCode}";
            if (e is OperationCanceledException) return "cancelled";
        }
        if (error is WebSocketException ws) return $"ws-{ws.WebSocketErrorCode}";
        return error.GetBaseException().GetType().Name;
    }
}
