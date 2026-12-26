using System;
using System.Linq;
using System.Net;
using System.Net.NetworkInformation;
using System.Threading;
using System.Threading.Tasks;
using Mono.Nat;

namespace Zvonilka;

internal static class Router
{
    public static IPAddress[] Addresses() => NetworkInterface.GetAllNetworkInterfaces()
        .Where(n => n.OperationalStatus == OperationalStatus.Up && n.NetworkInterfaceType != NetworkInterfaceType.Loopback)
        .Select(n => n.GetIPProperties())
        .OrderByDescending(p => p.GatewayAddresses.Count > 0)
        .SelectMany(p => p.UnicastAddresses.Select(a => a.Address))
        .Where(Invitation.ValidAddress).Distinct().ToArray();

    // Discovery is shared with the standalone test, which never creates mappings.
    internal static async Task<(INatDevice, IPAddress)> Discover(CancellationToken token)
    {
        var found = new TaskCompletionSource<INatDevice>(TaskCreationOptions.RunContinuationsAsynchronously);
        void Found(object sender, DeviceEventArgs e) => found.TrySetResult(e.Device);
        NatUtility.DeviceFound += Found;
        try
        {
            NatUtility.StartDiscovery(NatProtocol.Upnp);
            if (await Task.WhenAny(found.Task, Task.Delay(4000, token)) != found.Task)
                throw new TimeoutException();
        }
        finally
        {
            NatUtility.DeviceFound -= Found;
            NatUtility.StopDiscovery();
        }
        var router = await found.Task;
        var external = router.GetExternalIPAsync();
        if (await Task.WhenAny(external, Task.Delay(4000, token)) != external) throw new TimeoutException();
        var address = await external;
        NetworkLog.Add("upnp wan=" + NetworkLog.Address(address));
        return (router, address);
    }

    // Only lease the port while the room is waiting. Never replace an existing rule.
    public static async Task MapAsync(Action<IPAddress?> report, CancellationToken token)
    {
        try
        {
            var (router, address) = await Discover(token);
            if (!Invitation.IsPublic(address))
            {
                report(null);
                return;
            }

            try
            {
                await router.GetSpecificMappingAsync(Protocol.Tcp, Invitation.Port);
                NetworkLog.Add("upnp tcp port already in use");
                report(null);
                return;
            }
            catch (MappingException e) when ((int)e.ErrorCode == 714) { /* NoSuchEntryInArray */ }

            token.ThrowIfCancellationRequested();
            var mapping = await router.CreatePortMapAsync(
                new Mapping(Protocol.Tcp, Invitation.Port, Invitation.Port, 600, "Zvonilka"));
            try
            {
                NetworkLog.Add("upnp tcp mapped");
                report(address);
                await Task.Delay(Timeout.Infinite, token);
            }
            finally { await router.DeletePortMapAsync(mapping); }
        }
        catch (Exception) when (token.IsCancellationRequested) { }
        catch (Exception ex)
        {
            NetworkLog.Add("upnp " + NetworkLog.Error(ex));
            report(null);
        }
    }
}
