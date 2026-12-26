using System;
using System.Diagnostics;
using System.IO;
using System.Text;
using System.Threading;
using System.Threading.Tasks;

namespace Zvonilka;

internal static class IceRoute
{
    internal const string Protocol = "ICE UDP · DTLS";
    private const int ExchangeMs = 6500, ChecksMs = 4500, HandshakeMs = 4000;
    internal const int RetryLimitMs = ExchangeMs + ChecksMs + HandshakeMs + 1000;

    internal static async Task<IVoiceLink> Connect(Offer offer, CancellationToken token)
    {
        await Task.Delay(120, token);
        Relay? pair = null;
        using (var timeout = CancellationTokenSource.CreateLinkedTokenSource(token))
        {
            timeout.CancelAfter(4200);
            try
            {
                pair = await Relay.Open(offer, false, timeout.Token, group: true, ice: true)
                    ?? throw new IOException();
                await pair.WaitPair(false, timeout.Token);
            }
            catch (Exception ex)
            {
                pair?.Dispose();
                NetworkLog.Add("ice guest " + (token.IsCancellationRequested ? "cancelled" :
                    timeout.IsCancellationRequested ? "timeout" : NetworkLog.Error(ex)) + " stage=pair");
                throw;
            }
        }
        using (pair) return await Negotiate(pair, offer, false, token);
    }

    // Exchange candidate lists over a short-lived, separately authenticated
    // signalling channel. The chosen pair then gets its own DTLS session.
    internal static Task<IVoiceLink> Negotiate(Relay pair, Offer offer, bool host, CancellationToken token,
        int testDelayMs = 0)
        => Establish(offer, host, token, async (ice, exchange) =>
        {
            using var signalling = await pair.Secure(offer, host, exchange);
            using var abort = exchange.Register(pair.Close);
            if (testDelayMs > 0) await Task.Delay(testDelayMs, exchange);
            void Receive() => ice.SetRemote(Encoding.ASCII.GetString(PeerPipe.ReadOne(signalling)));
            if (host) Receive();
            var description = await ice.Gather(exchange);
            PeerPipe.SendOne(signalling, Encoding.ASCII.GetBytes(description));
            if (!host) Receive();
        });

    internal static async Task<IVoiceLink> Establish(Offer offer, bool host, CancellationToken token,
        Func<IceTransport, CancellationToken, Task> exchange)
    {
        var ice = new IceTransport();
        using var limit = CancellationTokenSource.CreateLinkedTokenSource(token);
        var clock = Stopwatch.StartNew();
        string side = host ? "host" : "guest", stage = "exchange";
        void Begin(string name, int budget)
        {
            limit.Token.ThrowIfCancellationRequested();
            stage = name;
            clock.Restart();
            limit.CancelAfter(budget);
            NetworkLog.Add($"ice {side} stage={stage} budget={budget}ms");
        }
        try
        {
            // Slow signalling must not consume the time for UDP checks or DTLS.
            // The outer route race can still stop all three phases immediately.
            Begin("exchange", ExchangeMs);
            await exchange(ice, limit.Token);
            Begin("checks", ChecksMs);
            await ice.WaitPair(limit.Token);
            Begin("dtls", HandshakeMs);
            UdpLink link;
            using (limit.Token.Register(ice.Interrupt))
                link = await Task.Run(() => new UdpLink(ice, host, offer, Protocol), limit.Token);
            limit.Token.ThrowIfCancellationRequested();
            NetworkLog.Add("ice DTLS ready");
            return link;
        }
        catch (Exception ex)
        {
            string reason = token.IsCancellationRequested ? "cancelled" :
                limit.IsCancellationRequested ? "timeout" : NetworkLog.Error(ex);
            NetworkLog.Add($"ice {side} {reason} stage={stage} elapsed={clock.ElapsedMilliseconds}ms");
            // Destroy can join a native DNS worker. Don't block a faster path
            // while cancelling the losing ICE attempt.
            if (limit.IsCancellationRequested) _ = Task.Run(ice.Close);
            else ice.Close();
            throw;
        }
    }
}

// Once admitted, use the authenticated control link for fresh ICE credentials.
// An old reply must never complete the next generation's checks.
internal sealed partial class PeerPipe
{
    internal volatile bool SupportsIce;
    private int lastIce = Environment.TickCount - 60000;
    internal bool PermitIce() => Permit(ref lastIce, 10000);
    internal sealed class IceAttempt
    {
        internal readonly Guid Id = Guid.NewGuid();
        internal readonly TaskCompletionSource<string> Reply = new(TaskCreationOptions.RunContinuationsAsynchronously);
    }
    internal volatile IceAttempt? PendingIce;

    internal void SignalIce(Guid id, string text)
    {
        var message = new byte[17 + text.Length];
        message[0] = Conference.IceSignal;
        id.ToByteArray().CopyTo(message, 1);
        Encoding.ASCII.GetBytes(text, 0, text.Length, message, 17);
        Post(message);
    }

    internal async Task<IVoiceLink> RetryIce(Offer offer, CancellationToken token)
    {
        var attempt = new IceAttempt();
        PendingIce = attempt;
        try
        {
            return await IceRoute.Establish(offer, false, token, async (ice, exchange) =>
            {
                using var cancel = exchange.Register(() => attempt.Reply.TrySetCanceled());
                SignalIce(attempt.Id, await ice.Gather(exchange));
                ice.SetRemote(await attempt.Reply.Task);
            });
        }
        finally { PendingIce = null; }
    }
}

internal sealed partial class Conference
{
    internal const byte IceSignal = 18;
    private void HandleIce(PeerPipe source, byte[] data, int offset, int size)
    {
        if (!internet || !source.Cloud || size is < 18 or > 1210) return;
        Guid id = ReadId(data, offset + 1);
        string text = Encoding.ASCII.GetString(data, offset + 17, size - 17);
        if (!Hosting)
        {
            var attempt = source.PendingIce;
            if (attempt?.Id == id) attempt.Reply.TrySetResult(text);
            return;
        }
        if (!source.PermitIce() || Invite is not Offer offer || SigningRoom is not Room room) return;
        _ = Task.Run(async () =>
        {
            try
            {
                using var link = await IceRoute.Establish(offer, true, source.End, async (ice, exchange) =>
                {
                    ice.SetRemote(text);
                    source.SignalIce(id, await ice.Gather(exchange));
                });
                using var abort = source.End.Register(link.Abort);
                var hello = PeerPipe.ReadOne(link);
                if (hello.Length == 33 && hello[0] == Upgrade)
                    AcceptUpgrade(hello, link, room, source.End, source);
            }
            catch (Exception ex) { NetworkLog.Add("ice retry host " + NetworkLog.Error(ex)); }
        });
    }
}
