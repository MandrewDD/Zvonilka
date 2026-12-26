using System;
using System.Diagnostics;
using System.IO;
using System.Net;
using System.Threading;
using System.Threading.Tasks;

namespace Zvonilka;

// Runs only on request. No real room, audio devices, TURN credentials or port leases.
internal static class NetworkTest
{
    internal static async Task<bool> Run()
    {
        NetworkLog.Start("network-test");
        using var deadline = new CancellationTokenSource(36000);
        var token = deadline.Token;
        var addresses = Router.Addresses();
        NetworkLog.Add("interfaces " + NetworkLog.Addresses(addresses));
        if (!Array.Exists(addresses, a => a.AddressFamily == System.Net.Sockets.AddressFamily.InterNetworkV6 && Invitation.IsPublic(a)))
            NetworkLog.Add("Нет публичного IPv6 на активных интерфейсах.");
        var discovery = Task.Run(async () =>
        {
            try
            {
                var (_, address) = await Router.Discover(token);
                if (!Invitation.IsPublic(address))
                    NetworkLog.Add("У роутера нет публичного IPv4. Перенаправления порта на нём может быть недостаточно.");
            }
            catch (Exception ex) { NetworkLog.Add("upnp " + NetworkLog.Error(ex)); }
        });
        var stun = Task.Run(() =>
        {
            try { Stun.CompareMappings(token); }
            catch (Exception ex) { NetworkLog.Add("stun " + NetworkLog.Error(ex)); }
        });
        bool success = false;
        try
        {
            await WebSocketPair(token);
            NetworkLog.Add("WebSocket передал все 300 пакетов в каждую сторону.");
            success = true;
        }
        catch (Exception ex) { NetworkLog.Add("wss failed " + NetworkLog.Error(ex)); }
        await Task.WhenAll(stun, discovery);
        return success;
    }

    private static async Task WebSocketPair(CancellationToken token)
    {
        using var room = new Room(IPAddress.Loopback, 0);
        var ip = IPAddress.Loopback;
        var offer = new Offer(room.Invite(ip), new[] { ip }, Array.Empty<IPEndPoint>());
        using var host = await Relay.Open(offer, true, token, true, true) ?? throw new IOException();
        using var guest = await Relay.Open(offer, false, token, true, true) ?? throw new IOException();
        await Task.WhenAll(host.WaitPair(true, token), guest.WaitPair(false, token));
        using var stopHost = token.Register(host.Close);
        using var stopGuest = token.Register(guest.Close);
        try
        {
            var links = await Task.WhenAll(host.Secure(offer, true, token), guest.Secure(offer, false, token));
            using var a = links[0];
            using var b = links[1];
            const int frames = 300;
            var sw = Stopwatch.StartNew();
            async Task Send(IVoiceLink link, byte marker)
            {
                // A heartbeat, then traffic similar to pairs of 20 ms speech frames.
                for (int i = 0; i < frames; i++)
                {
                    int size = i < 3 ? 8 : 200;
                    var packet = new byte[size + 2];
                    packet[1] = (byte)size;
                    packet[2] = marker;
                    Buffer.BlockCopy(BitConverter.GetBytes(i), 0, packet, 3, 4);
                    link.Send(packet, packet.Length);
                    int due = i < 3 ? (i + 1) * 1000 : 3000 + (i - 2) * 40;
                    int pause = due - (int)sw.ElapsedMilliseconds;
                    if (pause > 0) await Task.Delay(pause, token);
                }
            }
            void Read(IVoiceLink link, Relay socket, byte expected)
            {
                var bytes = new byte[1300];
                int i = 0;
                try
                {
                    for (; i < frames; i++)
                    {
                        if (link.Receive(bytes) != (i < 3 ? 8 : 200) || bytes[0] != expected ||
                            BitConverter.ToInt32(bytes, 1) != i) throw new InvalidDataException();
                        if (i == 2 || (i + 1) % 50 == 0) NetworkLog.Add($"{socket.Traffic} frames={i+1}");
                    }
                }
                catch (Exception ex)
                {
                    NetworkLog.Add($"{socket.Traffic} frames={i} {NetworkLog.Error(ex)}");
                    throw;
                }
            }
            await Task.WhenAll(Task.Run(() => Read(a, host, 2)), Task.Run(() => Read(b, guest, 1)),
                Task.Run(() => Send(a, 1)), Task.Run(() => Send(b, 2)));
        }
        finally { guest.Close(); host.Close(); }
    }
}
