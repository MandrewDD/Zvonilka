using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Linq;
using System.Net;
using System.Net.Sockets;
using System.Threading;
using Org.BouncyCastle.Utilities;

namespace Zvonilka;

internal sealed class Punch : IDisposable
{
    private readonly Socket socket = new Socket(AddressFamily.InterNetwork, SocketType.Dgram, ProtocolType.Udp);
    private Stun? stun;
    private volatile IPEndPoint? reply;
    private bool transferred;
    public volatile bool PeerDetected;
    internal int Sent { get; private set; }
    public IPEndPoint? External { get; private set; }
    internal int Port => ((IPEndPoint)socket.LocalEndPoint).Port;

    public Punch(IPAddress? bind = null)
    {
        socket.Bind(new IPEndPoint(bind ?? IPAddress.Any, 0));
        // Ignore asynchronous ICMP errors on unconnected Windows UDP sockets.
        socket.IOControl((IOControlCode)(-1744830452), BitConverter.GetBytes(false), null);
    }

    public void Discover(CancellationToken token) => (stun, External) = Stun.Discover(socket, token);

    public IEnumerable<IPEndPoint> Candidates(IPAddress? lan)
    {
        if (External != null) yield return External;
        if (lan != null) yield return new IPEndPoint(lan, Port);
    }

    public void SetReply(IPEndPoint address) => reply = address;
    internal Socket SharedSocket => socket;
    internal void Refresh() => stun?.Send(socket);

    public UdpLink Connect(Offer offer, bool host, CancellationToken token, Offer? media = null)
    {
        Match(offer, host, token);
        using var abort = token.Register(socket.Close);
        var link = new UdpLink(socket, host, media ?? offer);
        token.ThrowIfCancellationRequested();
        transferred = true;
        return link;
    }

    internal void Match(Offer offer, bool host, CancellationToken token)
    {
        byte[] request = offer.Probe(host), expected = offer.Probe(!host);
        byte[] packet = new byte[2048];
        var clock = Stopwatch.StartNew();
        long next = 0, refresh = 12000;
        IPEndPoint? target = null;
        long started = 0;
        using var abort = token.Register(socket.Close);
        while (true)
        {
            token.ThrowIfCancellationRequested();
            long now = clock.ElapsedMilliseconds;
            if (now >= refresh)
            {
                stun?.Send(socket);
                refresh = now + 12000;
            }
            if (host && target != reply)
            {
                target = reply;
                started = next = now;
            }
            if (now >= next)
            {
                if (!host)
                {
                    foreach (var ep in offer.Udp) TrySend(request, ep);
                }
                else if (target != null && now - started < 45000) TrySend(request, target);
                next = now + (now - started < 3000 ? 180 : 700);
            }
            if (!socket.Poll(80000, SelectMode.SelectRead)) continue;
            EndPoint source = new IPEndPoint(IPAddress.Any, 0);
            int n;
            try { n = socket.ReceiveFrom(packet, ref source); }
            catch (SocketException e) when (e.SocketErrorCode == SocketError.MessageSize) { continue; }
            if (n != expected.Length || !Arrays.FixedTimeEquals(n, packet, 0, expected, 0)) continue;
            PeerDetected = true;
            socket.Connect(source);
            socket.Send(request);
            token.ThrowIfCancellationRequested();
            return;
        }
    }

    private void TrySend(byte[] data, IPEndPoint address)
    {
        try { socket.SendTo(data, address); Sent++; }
        catch (SocketException) { }
    }

    public void Dispose()
    {
        if (!transferred) socket.Close();
    }
}
