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

    // Only lease the port while the room is waiting. Never replace an existing rule.
    public static async Task MapAsync(Action<IPAddress?, string> report, CancellationToken token)
    {
        var found = new TaskCompletionSource<INatDevice>(TaskCreationOptions.RunContinuationsAsynchronously);
        void Found(object sender, DeviceEventArgs e) => found.TrySetResult(e.Device);
        try
        {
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
            var address = await router.GetExternalIPAsync();
            if (!Invitation.IsPublic(address))
            {
                report(null, "У роутера нет публичного IPv4. Подключайтесь в одной сети или поменяйтесь ролями.");
                return;
            }

            try
            {
                await router.GetSpecificMappingAsync(Protocol.Tcp, Invitation.Port);
                report(null, "Порт уже настроен. Если он направлен на этот ПК, укажите внешний IP " + address);
                return;
            }
            catch (MappingException e) when ((int)e.ErrorCode == 714) { /* NoSuchEntryInArray */ }

            token.ThrowIfCancellationRequested();
            var mapping = await router.CreatePortMapAsync(
                new Mapping(Protocol.Tcp, Invitation.Port, Invitation.Port, 600, "Zvonilka"));
            try
            {
                report(address, "Роутер открыл TCP-порт 45831. Отправьте приглашение другу в личном сообщении.");
                await Task.Delay(Timeout.Infinite, token);
            }
            finally { await router.DeletePortMapAsync(mapping); }
        }
        catch (Exception) when (token.IsCancellationRequested) { }
        catch (Exception)
        {
            report(null, "UPnP недоступен. Для интернета перенаправьте TCP 45831 на этот ПК и укажите внешний IPv4.");
        }
    }
}
