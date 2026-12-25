using System;
using System.Collections.Generic;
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
        Action<Offer, Punch?, string> ready, CancellationToken token, Action<string>? progress = null)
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
            using var relay = internet ? await Relay.Open(offer, true, token) : null;
            token.ThrowIfCancellationRequested();
            var details = relay != null ? "Друг копирует ссылку и нажимает «Войти». Если прямой связи нет, попробуем через Cloudflare." :
                punch?.External != null ? "Cloudflare недоступен. Если друг пришлёт ответный код, вставьте его здесь." :
                ips.Any(Invitation.IsPublic) ? "Доступность через интернет зависит от настроек сети." :
                punch != null ? "STUN не ответил. Для звонка через интернет попробуйте вставить ответ друга." :
                "Доступна только локальная сеть или VPN. Для интернета попробуйте поменяться ролями.";
            ready(offer, punch, details);

            using var wait = CancellationTokenSource.CreateLinkedTokenSource(token);
            var paths = new List<Task<IVoiceLink>> { Task.Run<IVoiceLink>(() => host.WaitForGuest(wait.Token)) };
            if (punch != null) paths.Add(Task.Run<IVoiceLink>(() => punch.Connect(offer, true, wait.Token)));
            var listening = relay?.Listen(offer, punch, wait.Token);
            if (listening != null) paths.Add(listening);
            try
            {
                while (true)
                {
                    var first = await Task.WhenAny(paths);
                    paths.Remove(first);
                    if (first.Status == TaskStatus.RanToCompletion || paths.Count == 0) return await first;
                    // A closed signalling channel must not kill an ongoing direct handshake.
                    try { await first; } catch (Exception) { token.ThrowIfCancellationRequested(); }
                    if (first == listening)
                        progress?.Invoke("Связь с Cloudflare прервалась. Прямой вход доступен. Для повтора с резервом создайте новую комнату.");
                }
            }
            finally
            {
                wait.Cancel();
                foreach (var path in paths)
                    try { (await path).Dispose(); } catch (Exception) when (wait.IsCancellationRequested) { }
            }
        }
        finally
        {
            lease.Cancel();
            await Task.WhenAny(mapping, Task.Delay(500));
        }
    }

    public static async Task<IVoiceLink> Join(Offer offer, bool internet, Action<string?> showReply,
        CancellationToken token, Action<string>? progress = null)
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
        if (!internet)
            throw new InvalidOperationException("Нет связи по TCP. Проверьте сеть и включите «Интернет» у обоих участников.");

        progress?.Invoke("Проверяем прямую связь…");
        using var punch = offer.Udp.Length > 0 ? new Punch() : null;
        var discovery = punch == null ? Task.CompletedTask : Task.Run(() => punch.Discover(token));
        using var relay = await Relay.Open(offer, false, token);
        await discovery;
        token.ThrowIfCancellationRequested();
        var reply = punch?.External == null ? null : offer.Reply(punch.External);
        using var limit = CancellationTokenSource.CreateLinkedTokenSource(token);
        limit.CancelAfter(TimeSpan.FromMinutes(2));
        var connection = punch == null ? null : Task.Run(() => punch.Connect(offer, false, limit.Token));
        try
        {
            bool automatic = relay != null;
            if (relay != null && reply != null)
            {
                try { await relay.Signal(reply, token); }
                catch (Exception) { token.ThrowIfCancellationRequested(); automatic = false; }
            }
            if (connection != null)
            {
                await Task.WhenAny(connection, Task.Delay(automatic ? 5000 : 1800, token));
                token.ThrowIfCancellationRequested();
                if (!automatic)
                {
                    if (!connection.IsCompleted) showReply(reply);
                    return await connection;
                }
                // Stop probing before the relay handshake. Never start two audio channels.
                if (!punch!.PeerDetected && !connection.IsCompleted) limit.Cancel();
                try { return await connection; }
                catch (Exception) when (!token.IsCancellationRequested) { }
            }
            token.ThrowIfCancellationRequested();
            if (relay == null) throw new InvalidOperationException("Нет прямой связи и доступа к Cloudflare.");
            progress?.Invoke("Подключаемся через Cloudflare…");
            await relay.Signal(offer.RelayRequest, token);
            return await relay.Secure(offer, false, token);
        }
        catch (Exception) when (limit.IsCancellationRequested && !token.IsCancellationRequested)
        {
            throw new TimeoutException("Не удалось соединиться. Проверьте доступ к Cloudflare и создайте комнату заново.");
        }
        finally { limit.Cancel(); }
    }
}
