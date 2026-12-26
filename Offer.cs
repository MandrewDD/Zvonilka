using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;
using Org.BouncyCastle.Utilities;

namespace Zvonilka;

// A room advertises TCP addresses and the local and mapped UDP ports.
// The optional return message is authenticated with the secret from this room.
internal sealed class Offer
{
    private const string Prefix = "zvonilka://join/";
    public string Link => Prefix + ToString();
    public readonly Invitation Tcp;
    public readonly IPAddress[] Addresses;
    public readonly IPEndPoint[] Udp;
    public readonly bool Legacy;

    public Offer(Invitation tcp, IEnumerable<IPAddress> addresses, IEnumerable<IPEndPoint> udp, bool legacy = false)
    {
        Tcp = tcp;
        Addresses = addresses.Distinct().Take(4).ToArray();
        Udp = udp.Distinct().Take(2).ToArray();
        Legacy = legacy;
    }

    private static string Encode(byte[] data) =>
        Convert.ToBase64String(data).Replace('+', '-').Replace('/', '_').TrimEnd('=');

    private static byte[] Decode(string text)
    {
        if (text.Length > 256) throw new FormatException();
        var data = Convert.FromBase64String(text.Replace('-', '+').Replace('_', '/').PadRight((text.Length + 3) / 4 * 4, '='));
        if (Encode(data) != text) throw new FormatException();
        return data;
    }

    private static void WriteEndpoint(BinaryWriter w, IPEndPoint ep)
    {
        w.Write(ep.Address.GetAddressBytes());
        w.Write((ushort)ep.Port);
    }

    private static IPEndPoint ReadEndpoint(BinaryReader r)
    {
        var address = new IPAddress(r.ReadBytes(4));
        var port = r.ReadUInt16();
        if (!Invitation.ValidAddress(address) || port == 0) throw new FormatException();
        return new IPEndPoint(address, port);
    }

    public override string ToString()
    {
        using var stream = new MemoryStream();
        using var w = new BinaryWriter(stream);
        w.Write(Tcp.Pin);
        w.Write(Tcp.Ticket);
        w.Write((byte)Addresses.Length);
        foreach (var ip in Addresses)
        {
            var data = ip.GetAddressBytes();
            w.Write((byte)data.Length);
            w.Write(data);
        }
        foreach (var ep in Udp) WriteEndpoint(w, ep);
        return "zv2_" + Encode(stream.ToArray());
    }

    public static Offer Parse(string text)
    {
        text = text.Trim();
        if (text.StartsWith(Prefix, StringComparison.OrdinalIgnoreCase))
            text = text.Substring(Prefix.Length);
        try
        {
            if (text.StartsWith("zv1_", StringComparison.Ordinal))
            {
                var old = Invitation.Parse(text);
                return new Offer(old, new[] { old.Address }, Array.Empty<IPEndPoint>(), true);
            }
            if (!text.StartsWith("zv2_", StringComparison.Ordinal)) throw new FormatException();
            using var stream = new MemoryStream(Decode(text.Substring(4)));
            using var r = new BinaryReader(stream);
            var pin = r.ReadBytes(32);
            var ticket = r.ReadBytes(16);
            int count = r.ReadByte();
            if (count < 1 || count > 4) throw new FormatException();
            var ips = new IPAddress[count];
            for (int i = 0; i < count; i++)
            {
                int size = r.ReadByte();
                if (size != 4 && size != 16) throw new FormatException();
                ips[i] = new IPAddress(r.ReadBytes(size));
                if (!Invitation.ValidAddress(ips[i])) throw new FormatException();
            }
            var udp = new List<IPEndPoint>();
            while (stream.Position < stream.Length) udp.Add(ReadEndpoint(r));
            var offer = new Offer(new Invitation(ips[0], pin, ticket), ips, udp);
            if (offer.ToString() != text) throw new FormatException();
            return offer;
        }
        catch (Exception e) when (e is ArgumentException or IOException or FormatException)
        {
            throw new FormatException("Скопируйте приглашение из чата и нажмите «Войти».");
        }
    }

    private byte[] Tag(byte[] data)
    {
        using var hmac = new HMACSHA256(Tcp.Ticket);
        return hmac.ComputeHash(data);
    }

    public string Reply(IPEndPoint ep)
    {
        using var stream = new MemoryStream();
        using var w = new BinaryWriter(stream);
        WriteEndpoint(w, ep);
        var data = stream.ToArray();
        return "zvr_" + Encode(data.Concat(Tag(data)).ToArray());
    }

    public IPEndPoint ReadReply(string text)
    {
        text = text.Trim();
        if (!text.StartsWith("zvr_", StringComparison.Ordinal)) throw new FormatException();
        var bytes = Decode(text.Substring(4));
        if (bytes.Length != 38 || !Arrays.FixedTimeEquals(Tag(bytes.Take(6).ToArray()), bytes.Skip(6).ToArray()))
            throw new FormatException();
        using var reader = new BinaryReader(new MemoryStream(bytes));
        var endpoint = ReadEndpoint(reader);
        if (!Invitation.IsPublic(endpoint.Address)) throw new FormatException();
        return endpoint;
    }

    public byte[] Probe(bool host) => Tag(new byte[] { 0x5a, 0x56, 2, host ? (byte)1 : (byte)0 });
    public byte[] MediaKey() => Tag(new byte[] { 0x5a, 0x56, 2, 2 });
    // Never send the invitation or the key used to authenticate the audio to the rendezvous service.
    public string RoomId => "zv1-" + Encode(Tag(new byte[] { 0x5a, 0x56, 2, 3 }));
    public string TurnRoomId => "zv1-" + Encode(Tag(new byte[] { 0x5a, 0x56, 2, 5 }));
    public string IceRoomId => "zv1-" + Encode(Tag(new byte[] { 0x5a, 0x56, 2, 8 }));
    public string TurnRequest(bool tls) => "relay-" + Encode(Tag(new byte[] { 0x5a, 0x56, 2, tls ? (byte)7 : (byte)6 }));
    public string RelayRequest => "relay-" + Encode(Tag(new byte[] { 0x5a, 0x56, 2, 4 }));
}
