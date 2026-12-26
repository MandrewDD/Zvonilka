using System;
using System.IO;
using System.Text;
using System.Threading;
using System.Threading.Tasks;

namespace Zvonilka;

internal static class IceRoute
{
    internal const string Protocol = "ICE UDP · DTLS";

    internal static async Task<IVoiceLink> Connect(Offer offer, CancellationToken token)
    {
        await Task.Delay(120, token);
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
        timeout.CancelAfter(4200);
        try
        {
            using var pair = await Relay.Open(offer, false, timeout.Token, group: true, ice: true)
                ?? throw new IOException();
            await pair.WaitPair(false, timeout.Token);
            return await Negotiate(pair, offer, false, timeout.Token);
        }
        catch (Exception ex)
        {
            NetworkLog.Add("ice guest " + (token.IsCancellationRequested ? "cancelled" :
                timeout.IsCancellationRequested ? "timeout" : NetworkLog.Error(ex)));
            throw;
        }
    }

    // Exchange candidate lists over a short-lived, separately authenticated
    // signalling channel. The chosen pair then gets its own DTLS session.
    internal static Task<IVoiceLink> Negotiate(Relay pair, Offer offer, bool host, CancellationToken token)
        => Establish(offer, host, token, async ice =>
        {
            using var signalling = await pair.Secure(offer, host, token);
            using var abort = token.Register(pair.Close);
            void Receive() => ice.SetRemote(Encoding.ASCII.GetString(PeerPipe.ReadOne(signalling)));
            if (host) Receive();
            var description = await ice.Gather(token);
            PeerPipe.SendOne(signalling, Encoding.ASCII.GetBytes(description));
            if (!host) Receive();
        });

    internal static async Task<IVoiceLink> Establish(Offer offer, bool host, CancellationToken token,
        Func<IceTransport, Task> exchange)
    {
        var ice = new IceTransport();
        try
        {
            using var stop = token.Register(ice.Interrupt);
            await exchange(ice);
            await ice.WaitPair(token);
            var link = await Task.Run(() => new UdpLink(ice, host, offer, Protocol), token);
            token.ThrowIfCancellationRequested();
            NetworkLog.Add("ice DTLS ready");
            return link;
        }
        catch
        {
            // Destroy can join a native DNS worker. Don't block a faster path
            // while cancelling the losing ICE attempt.
            if (token.IsCancellationRequested) _ = Task.Run(ice.Close);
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
            using var cancel = token.Register(() => attempt.Reply.TrySetCanceled());
            return await IceRoute.Establish(offer, false, token, async ice =>
            {
                SignalIce(attempt.Id, await ice.Gather(token));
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
                using var limit = CancellationTokenSource.CreateLinkedTokenSource(source.End);
                limit.CancelAfter(8500);
                using var link = await IceRoute.Establish(offer, true, limit.Token, async ice =>
                {
                    ice.SetRemote(text);
                    source.SignalIce(id, await ice.Gather(limit.Token));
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
