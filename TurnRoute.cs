using System;
using System.IO;
using System.Threading;
using System.Threading.Tasks;

namespace Zvonilka;

// Pilot only. A distinct rendezvous leaves the existing WebSocket available for fallback.
// The broker authorizes a guest for one room and a short time. Neither side sends its
// TURN password or the invitation over the rendezvous channel.
internal static class TurnRoute
{
    internal static bool Enabled;
    internal static bool PilotOpen => DateTimeOffset.UtcNow.ToUnixTimeMilliseconds() < 1798314044101L;
    internal static bool PreferTurn;
    internal static bool ForceTls;
    internal static bool NoHostForTest;
    internal static bool CanHost => Enabled && PilotOpen && !NoHostForTest && TurnAccess.Enabled;

    internal static async Task<IVoiceLink?> TryGuest(Offer offer, bool tls, CancellationToken token)
    {
        if (!PilotOpen) return null;
        using var limit = CancellationTokenSource.CreateLinkedTokenSource(token);
        try
        {
            limit.CancelAfter(2600);
            using var pair = await Relay.Open(offer, false, limit.Token, group: true, turn: true);
            if (pair == null) return null;
            await pair.WaitPair(false, limit.Token);
            limit.CancelAfter(11000);
            return await Negotiate(pair, offer, false, tls || ForceTls, limit.Token);
        }
        catch (Exception) when (!token.IsCancellationRequested) { return null; }
    }

    internal static async Task<IVoiceLink> Negotiate(Relay pair, Offer offer, bool hosting, bool tls, CancellationToken token)
    {
        TurnAccess access;
        if (hosting)
        {
            string request = await pair.ReadSignal(token);
            tls = request == offer.TurnRequest(true);
            if (!tls && request != offer.TurnRequest(false)) throw new InvalidDataException();
            access = await TurnAccess.Get(offer.TurnRoomId, null, token);
            if (access.Ticket?.Length != 43) throw new InvalidDataException();
            await pair.Signal("relay-" + access.Ticket, token);
        }
        else
        {
            await pair.Signal(offer.TurnRequest(tls), token);
            string ticket = await pair.ReadSignal(token);
            if (!ticket.StartsWith("relay-", StringComparison.Ordinal)) throw new InvalidDataException();
            access = await TurnAccess.Get(offer.TurnRoomId, ticket.Substring(6), token);
        }

        TurnTransport transport;
        try { transport = await Task.Run(() => TurnTransport.Allocate(access, tls, token), token); }
        catch (Exception) when (!tls && !token.IsCancellationRequested)
        {
            transport = await Task.Run(() => TurnTransport.Allocate(access, true, token), token);
        }
        try
        {
            using var abort = token.Register(transport.Close);
            await pair.Signal(offer.Reply(transport.Local), token);
            var peer = offer.ReadReply(await pair.ReadSignal(token));
            var link = await Task.Run(() =>
            {
                transport.Permit(peer);
                return new UdpLink(transport, hosting, offer, transport.Name + " · DTLS");
            }, token);
            token.ThrowIfCancellationRequested();
            return link;
        }
        catch { transport.Close(); throw; }
    }
}
