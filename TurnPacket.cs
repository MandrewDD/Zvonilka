using System;
using System.Collections.Generic;
using System.IO;
using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;
using Org.BouncyCastle.Utilities;

namespace Zvonilka;

// RFC 8489 / RFC 8656, IPv4 relay, long-term credentials, Send/Data indications.
internal sealed class TurnPacket
{
    private static readonly RandomNumberGenerator Random = RandomNumberGenerator.Create();
    private const int Header = 20;
    private readonly byte[] data;
    internal int Type => Word(data, 0);
    internal static int Word(byte[] b, int i) => (b[i] << 8) | b[i + 1];
    private static void Set(byte[] b, int i, int v) { b[i] = (byte)(v >> 8); b[i + 1] = (byte)v; }
    private readonly Dictionary<int, byte[]> fields = new();
    private int integrity;
    internal byte[]? Get(int tag) => fields.TryGetValue(tag, out var value) ? value : null;
    internal byte[] Need(int tag) => Get(tag) ?? throw new InvalidDataException("TURN attribute " + tag);
    internal int Error => Get(9) is byte[] e && e.Length >= 4 ? (e[2] & 7) * 100 + e[3] : 0;
    internal bool Matches(byte[] request)
    {
        for (int i = 8; i < Header; i++) if (request[i] != data[i]) return false;
        return true;
    }

    internal TurnPacket(byte[] packet)
    {
        data = packet;
        if (data.Length < Header || (data.Length & 3) != 0 || data.Length != Header + Word(data, 2) ||
            Word(data, 4) != 0x2112 || Word(data, 6) != 0xa442) throw new InvalidDataException();
        for (int pos = Header; pos < data.Length;)
        {
            int type = Word(data, pos), size = Word(data, pos + 2);
            if (pos + 4 + size > data.Length) throw new InvalidDataException();
            var value = new byte[size];
            Buffer.BlockCopy(data, pos + 4, value, 0, size);
            if (!fields.ContainsKey(type)) fields.Add(type, value);
            if (type == 8) { integrity = pos; break; }
            pos += 4 + ((size + 3) & ~3);
        }
    }

    internal bool Valid(byte[] key)
    {
        if (integrity == 0 || Need(8).Length != 20) return false;
        byte[] prefix = new byte[integrity];
        Buffer.BlockCopy(data, 0, prefix, 0, integrity);
        Set(prefix, 2, integrity + 24 - Header);
        using var mac = new HMACSHA1(key);
        return Arrays.FixedTimeEquals(Need(8), mac.ComputeHash(prefix));
    }

    internal static byte[] Make(int type, byte[]? key, params (int Tag, byte[] Bytes)[] fields)
    {
        int n = Header;
        foreach (var field in fields) n += 4 + ((field.Bytes.Length + 3) & ~3);
        byte[] b = new byte[n + (key == null ? 0 : 24)];
        Set(b, 0, type); Set(b, 2, b.Length - Header);
        Set(b, 4, 0x2112); Set(b, 6, 0xa442);
        Random.GetBytes(b, 8, 12);
        int offset = Header;
        foreach (var (tag, bytes) in fields)
        {
            Set(b, offset, tag); Set(b, offset + 2, bytes.Length);
            Buffer.BlockCopy(bytes, 0, b, offset + 4, bytes.Length);
            offset += 4 + ((bytes.Length + 3) & ~3);
        }
        if (key != null)
        {
            using var mac = new HMACSHA1(key);
            Set(b, n, 8); Set(b, n + 2, 20);
            Buffer.BlockCopy(mac.ComputeHash(b, 0, n), 0, b, n + 4, 20);
        }
        return b;
    }

    internal static byte[] Address(IPEndPoint ep)
    {
        if (ep.AddressFamily != AddressFamily.InterNetwork || ep.Port == 0 ||
            !Invitation.IsPublic(ep.Address)) throw new InvalidDataException();
        var b = new byte[8]; b[1] = 1;
        Set(b, 2, ep.Port ^ 0x2112);
        byte[] ip = ep.Address.GetAddressBytes();
        Set(b, 4, Word(ip, 0) ^ 0x2112); Set(b, 6, Word(ip, 2) ^ 0xa442);
        return b;
    }

    internal IPEndPoint Endpoint(int tag)
    {
        var b = Need(tag);
        if (b.Length != 8 || b[1] != 1) throw new InvalidDataException("TURN address family");
        var ip = new byte[4];
        Set(ip, 0, Word(b, 4) ^ 0x2112); Set(ip, 2, Word(b, 6) ^ 0xa442);
        var ep = new IPEndPoint(new IPAddress(ip), Word(b, 2) ^ 0x2112);
        if (!Invitation.IsPublic(ep.Address) || ep.Port == 0) throw new InvalidDataException();
        return ep;
    }
}
