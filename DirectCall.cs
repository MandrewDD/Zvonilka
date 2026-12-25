using System;
using System.IO;
using System.Linq;
using System.Net;
using System.Net.Sockets;
using System.Security.Authentication;
using System.Threading;
using System.Threading.Tasks;

namespace Zvonilka;

internal static class DirectCall
{
    public static async Task<IVoiceLink> Host(bool internet, IPAddress? manual,
        Action<Offer, Punch?, string> ready, CancellationToken token)
    {
        var local = Router.Addresses();
        if (local.Length == 0) throw new InvalidOperationException("Нет сетевого подключения.");
        var v4 = local.FirstOrDefault(a => a.AddressFamily == AddressFamily.InterNetwork);
        var v6 = local.FirstOrDefault(a => a.AddressFamily == AddressFamily.InterNetworkV6 && Invitation.IsPublic(a));
        using var host = await Task.Run(() => new Room());
        using var lease = CancellationTokenSource.CreateLinkedTokenSource(token);
        using var punch = internet && v4 != null ? new Punch() : null;
        var mapped = new TaskCompletionSource<IPAddress?>(TaskCreationOptions.RunContinuationsAsynchronously);
        Task mapping = Task.CompletedTask;
        if (punch != null && manual == null && !Invitation.IsPublic(v4!))
            mapping = Task.Run(() => Router.MapAsync(ip => mapped.TrySetResult(ip), lease.Token));
        else mapped.TrySetResult(null);

        try
        {
            var deadline = Task.Delay(4300, token);
            if (punch != null) await Task.Run(() => punch.Discover(token));
            await Task.WhenAny(mapped.Task, deadline);
            token.ThrowIfCancellationRequested();
            IPAddress? external = mapped.Task.IsCompleted ? mapped.Task.Result : null;
            var ips = new[] { manual, external, v6, v4, local[0] }.OfType<IPAddress>().Distinct().Take(4).ToArray();
            var offer = new Offer(host.Invite(ips[0]), ips, punch?.Candidates(v4) ?? Array.Empty<IPEndPoint>());
            var details = punch?.External != null ? "Если друг пришлёт ответный код, вставьте его здесь." :
                ips.Any(Invitation.IsPublic) ? "Доступность через интернет зависит от настроек сети." :
                punch != null ? "STUN не ответил. Для звонка через интернет попробуйте вставить ответ друга." :
                "Доступна только локальная сеть или VPN. Для интернета попробуйте поменяться ролями.";
            ready(offer, punch, details);

            if (punch == null) return await Task.Run(() => host.WaitForGuest(token));
            using var wait = CancellationTokenSource.CreateLinkedTokenSource(token);
            var tcp = Task.Run<IVoiceLink>(() => host.WaitForGuest(wait.Token));
            var udp = Task.Run<IVoiceLink>(() => punch.Connect(offer, true, wait.Token));
            var first = await Task.WhenAny(tcp, udp);
            var other = first == tcp ? udp : tcp;
            wait.Cancel();
            try { (await other).Dispose(); }
            catch (Exception) when (wait.IsCancellationRequested) { }
            return await first;
        }
        finally
        {
            lease.Cancel();
            await Task.WhenAny(mapping, Task.Delay(500));
        }
    }

    public static async Task<IVoiceLink> Join(Offer offer, bool internet, Action<string?> showReply,
        CancellationToken token)
    {
        if (offer.Legacy) return await Task.Run(() => Connection.Join(offer.Tcp, token));
        // Do not race two handshakes that could put the host and guest on different transports.
        foreach (var ip in offer.Addresses)
        {
            token.ThrowIfCancellationRequested();
            try
            {
                var invite = new Invitation(ip, offer.Tcp.Pin, offer.Tcp.Ticket);
                return await Task.Run(() => Connection.Join(invite, token, timeoutMs: 1800));
            }
            catch (Exception e) when (e is IOException or SocketException or AuthenticationException or ObjectDisposedException) { }
        }
        token.ThrowIfCancellationRequested();
        if (offer.Udp.Length == 0 || !internet)
            throw new InvalidOperationException("Нет связи по TCP. Проверьте сеть и включите STUN у обоих участников.");

        using var punch = new Punch();
        await Task.Run(() => punch.Discover(token));
        using var limit = CancellationTokenSource.CreateLinkedTokenSource(token);
        limit.CancelAfter(TimeSpan.FromMinutes(2));
        var connection = Task.Run(() => punch.Connect(offer, false, limit.Token));
        if (await Task.WhenAny(connection, Task.Delay(1800, token)) != connection && !token.IsCancellationRequested)
            showReply(punch.External == null ? null : offer.Reply(punch.External));
        try { return await connection; }
        catch (Exception) when (limit.IsCancellationRequested && !token.IsCancellationRequested)
        {
            throw new TimeoutException("Прямое соединение не удалось. Попробуйте поменяться ролями или использовать общую VPN.");
        }
    }
}
