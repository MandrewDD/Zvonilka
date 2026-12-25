using System;
using System.Linq;
using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;

namespace Zvonilka;

internal sealed class Invitation
{
    public const int Port = 45831;
    public readonly IPAddress Address;
    public readonly byte[] Pin;
    public readonly byte[] Ticket;

    public Invitation(IPAddress address, byte[] pin, byte[] ticket)
    {
        Address = address;
        Pin = pin;
        Ticket = ticket;
    }

    public static bool ValidAddress(IPAddress? ip)
    {
        if (ip == null || IPAddress.IsLoopback(ip)) return false;
        var b = ip.GetAddressBytes();
        if (ip.AddressFamily == AddressFamily.InterNetworkV6)
            return ip.ScopeId == 0 && ((b[0] & 0xe0) == 0x20 || (b[0] & 0xfe) == 0xfc);
        return b[0] > 0 && b[0] < 224 && b[0] != 127 && !(b[0] == 169 && b[1] == 254);
    }

    public static bool IsPublic(IPAddress address)
    {
        var b = address.GetAddressBytes();
        if (b.Length == 16) return ValidAddress(address) && (b[0] & 0xe0) == 0x20;
        return ValidAddress(address) && b[0] != 10 &&
            !(b[0] == 192 && b[1] == 168) &&
            !(b[0] == 172 && b[1] >= 16 && b[1] <= 31) &&
            !(b[0] == 100 && b[1] >= 64 && b[1] <= 127);
    }

    public override string ToString() => "zv1_" + Convert.ToBase64String(
        Address.GetAddressBytes().Concat(Pin).Concat(Ticket).ToArray())
        .Replace('+', '-').Replace('/', '_').TrimEnd('=');

    public static Invitation Parse(string value)
    {
        const string hint = "Вставьте полное приглашение из Звонилки. Оно начинается с zv1_";
        value = value.Trim();
        if ((value.Length != 74 && value.Length != 90) || !value.StartsWith("zv1_", StringComparison.Ordinal))
            throw new FormatException(hint);
        byte[] data;
        try { data = Convert.FromBase64String(value.Substring(4).Replace('-', '+').Replace('_', '/') + "=="); }
        catch (FormatException) { throw new FormatException(hint); }
        int n = data.Length - 48;
        if (n != 4 && n != 16) throw new FormatException(hint);
        var invite = new Invitation(new IPAddress(data.Take(n).ToArray()),
            data.Skip(n).Take(32).ToArray(), data.Skip(n + 32).ToArray());
        if (!ValidAddress(invite.Address) || invite.ToString() != value) throw new FormatException(hint);
        return invite;
    }

    public static byte[] Fingerprint(byte[] certificate)
    {
        using var hash = SHA256.Create();
        return hash.ComputeHash(certificate);
    }
}
