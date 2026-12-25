using System;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Net;
using System.Net.Sockets;
using System.Security.Authentication;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Threading;

namespace Zvonilka;

public partial class MainWindow : Window
{
    private readonly DispatcherTimer tick = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(100) };
    private readonly Stopwatch watch = new Stopwatch();
    private CancellationTokenSource? session;
    private Room? room;
    private AudioCall? call;
    private bool muted, deafened, closing, installing;
    private string lastAddress = "";

    public MainWindow()
    {
        InitializeComponent();
        Build.Content = "v" + Updater.Current;
        tick.Tick += (_, _) => RefreshCall();
        AudioButtons();
        Closing += (_, e) =>
        {
            if (installing) e.Cancel = true;
            if (session == null) return;
            closing = e.Cancel = true;
            session.Cancel();
        };
    }

    private void LicensesClick(object sender, RoutedEventArgs e)
    {
        using var text = new StreamReader(typeof(App).Assembly.GetManifestResourceStream("Zvonilka.THIRD-PARTY-NOTICES.txt"));
        new Window
        {
            Owner = this, Title = "Лицензии библиотек", Width = 620, Height = 470,
            WindowStartupLocation = WindowStartupLocation.CenterOwner,
            Content = new TextBox { Text = text.ReadToEnd(), IsReadOnly = true,
                TextWrapping = TextWrapping.Wrap, VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
                Padding = new Thickness(16) }
        }.ShowDialog();
    }

    private void MicClick(object sender, RoutedEventArgs e)
    {
        muted = !muted;
        AudioButtons();
    }

    private void SpeakerClick(object sender, RoutedEventArgs e)
    {
        deafened = !deafened;
        AudioButtons();
    }

    private void AudioButtons()
    {
        Mic.Content = muted ? "Микрофон выкл." : "Микрофон вкл.";
        Speaker.Content = deafened ? "Звук выкл." : "Звук вкл.";
        Mic.Background = muted ? Brushes.MistyRose : SpeakerDefault();
        Speaker.Background = deafened ? Brushes.MistyRose : SpeakerDefault();
        if (call == null) return;
        call.Muted = muted;
        call.Deafened = deafened;
    }

    private static SolidColorBrush SpeakerDefault() => new SolidColorBrush(Color.FromRgb(229, 235, 239));

    private void RefreshCall()
    {
        if (Waiting.IsVisible)
        {
            var remaining = TimeSpan.FromMinutes(10) - watch.Elapsed;
            Countdown.Text = "Одноразовое приглашение действует ещё " + remaining.ToString(@"mm\:ss");
            if (lastAddress == Address.Text) return;
            lastAddress = Address.Text;
            Copy.Content = "Скопировать приглашение";
            Copy.IsEnabled = IPAddress.TryParse(lastAddress, out var ip) && Invitation.ValidAddress(ip);
            Scope.Text = !Copy.IsEnabled ? "Укажите IPv4 или IPv6" :
                !Invitation.IsPublic(ip) ? "Локальный адрес · только в одной сети или VPN" :
                ip.AddressFamily == AddressFamily.InterNetworkV6 ? "Обоим нужен IPv6 · доступность не проверена" :
                "Внешний IPv4 · доступность не проверена";
        }
        if (call == null || !Calling.IsVisible) return;
        Duration.Text = watch.Elapsed.ToString(@"hh\:mm\:ss");
        Level.Value = muted ? 0 : call.LocalLevel;
        Incoming.Value = call.RemoteLevel;
        Remote.Text = call.PeerMuted ? "У собеседника выключен микрофон" : "Голос собеседника";
    }

    private void CodeChanged(object sender, TextChangedEventArgs e) =>
        Placeholder.Visibility = Code.Text.Length == 0 ? Visibility.Visible : Visibility.Hidden;

    private void CodeKey(object sender, KeyEventArgs e)
    {
        if (e.Key == Key.Enter && Home.IsEnabled) JoinClick(sender, e);
    }

    private void PasteClick(object sender, RoutedEventArgs e)
    {
        try { Code.Text = Clipboard.GetText().Trim(); Code.Focus(); }
        catch { Status.Text = "Буфер обмена занят. Попробуйте Ctrl+V."; }
    }

    private void CopyClick(object sender, RoutedEventArgs e)
    {
        if (room == null || !IPAddress.TryParse(Address.Text.Trim(), out var ip) || !Invitation.ValidAddress(ip)) return;
        try
        {
            Clipboard.SetText(room.Invite(ip).ToString());
            Copy.Content = "Скопировано ✓";
            Status.Text = "Отправьте код другу. Не публикуйте его в открытом доступе.";
        }
        catch { Status.Text = "Буфер обмена занят. Попробуйте ещё раз."; }
    }

    private void EndClick(object sender, RoutedEventArgs e)
    {
        End.IsEnabled = false;
        session?.Cancel();
    }

    private async void HostClick(object sender, RoutedEventArgs e) => await StartAsync(null);

    private async void JoinClick(object sender, RoutedEventArgs e)
    {
        try { await StartAsync(Invitation.Parse(Code.Text)); }
        catch (FormatException ex) { Status.Text = ex.Message; }
    }

    private async Task<Connection> HostAsync(CancellationToken token)
    {
        using var waiting = CancellationTokenSource.CreateLinkedTokenSource(token);
        using var lease = CancellationTokenSource.CreateLinkedTokenSource(waiting.Token);
        waiting.CancelAfter(TimeSpan.FromMinutes(10));
        var local = Router.Addresses().OrderBy(a => a.AddressFamily == AddressFamily.InterNetworkV6).ToArray();
        if (local.Length == 0) throw new InvalidOperationException("Нет сетевого подключения.");
        using var host = await Task.Run(() => new Room());
        room = host;
        Address.ItemsSource = local.Select(a => a.ToString()).ToArray();
        var preferred = local.FirstOrDefault(Invitation.IsPublic) ?? local[0];
        Address.Text = preferred.ToString();
        lastAddress = "";
        End.Content = "Закрыть комнату";
        Status.Text = "";
        Waiting.Visibility = Visibility.Visible;
        watch.Restart();
        tick.Start();
        RefreshCall();
        Task map = Task.CompletedTask;
        if (AutoMap.IsChecked == true && !Invitation.IsPublic(preferred))
        {
            Detail.Text = "Проверяем UPnP на роутере…";
            map = Task.Run(() => Router.MapAsync((external, message) =>
                Dispatcher.InvokeAsync(() =>
                {
                    if (lease.IsCancellationRequested || room != host) return;
                    if (external != null)
                    {
                        if (Copy.Content.ToString() != "Скопировано ✓" && Address.Text == preferred.ToString())
                            Address.Text = external.ToString();
                        else message = "Для интернета укажите " + external + " и скопируйте код заново.";
                    }
                    Detail.Text = message;
                }), lease.Token));
        }
        else Detail.Text = "Для звонка через интернет нужен доступ к TCP-порту 45831 на этом ПК.";
        try { return await Task.Run(() => host.WaitForGuest(waiting.Token)); }
        catch (Exception) when (waiting.IsCancellationRequested && !token.IsCancellationRequested)
        {
            throw new TimeoutException("Время ожидания истекло. Создайте новую комнату.");
        }
        finally
        {
            lease.Cancel();
            room = null;
            Waiting.Visibility = Visibility.Collapsed;
            await Task.WhenAny(map, Task.Delay(700));
        }
    }

    private async Task StartAsync(Invitation? invite)
    {
        if (session != null) return;
        using var current = new CancellationTokenSource();
        session = current;
        Update.IsEnabled = false;
        Home.Visibility = Visibility.Collapsed;
        End.IsEnabled = true;
        End.Content = "Отмена";
        End.Visibility = Visibility.Visible;
        Status.Text = invite == null ? "Создаём комнату…" : "Подключаемся…";
        try
        {
            using var link = invite == null ? await HostAsync(current.Token) :
                await Task.Run(() => Connection.Join(invite, current.Token));
            current.Token.ThrowIfCancellationRequested();
            Code.Clear();
            call = new AudioCall();
            AudioButtons();
            Status.Text = "Подключаем микрофон…";
            await Task.Run(() => call.Run(link, current.Token, () => Dispatcher.Invoke(() =>
            {
                watch.Restart();
                tick.Start();
                End.Content = "Завершить звонок";
                Calling.Visibility = Visibility.Visible;
                Status.Text = "";
                RefreshCall();
            })));
        }
        catch (Exception ex)
        {
            Status.Text = current.IsCancellationRequested ? "" : ex switch
            {
                TimeoutException => ex.Message,
                NAudio.MmException => "Проверьте микрофон, наушники и доступ к микрофону в Windows.",
                AuthenticationException => "Не удалось подтвердить приглашение. Попросите новый код.",
                SocketException when invite == null && call == null => "Порт 45831 занят. Закройте другую комнату.",
                InvalidOperationException when call == null => ex.Message,
                _ when call != null => "Связь прервана или собеседник завершил звонок.",
                _ => "Нет соединения. Проверьте приглашение и доступ к TCP 45831 или поменяйтесь ролями."
            };
        }
        finally
        {
            if (current.IsCancellationRequested) Status.Text = "";
            session = null;
            call = null;
            tick.Stop();
            Level.Value = 0;
            Home.Visibility = Visibility.Visible;
            Waiting.Visibility = Calling.Visibility = End.Visibility = Visibility.Collapsed;
            Update.IsEnabled = true;
            if (closing) Close();
        }
    }

    private async void UpdateClick(object sender, RoutedEventArgs e)
    {
        Update.IsEnabled = Home.IsEnabled = false;
        Status.Text = "Проверяем обновления на GitHub…";
        try
        {
            var next = await Updater.LatestAsync();
            if (!IsVisible) return;
            if (next.Version <= Updater.Current)
            {
                Status.Text = "Установлена последняя версия " + Updater.Current;
                return;
            }
            Status.Text = "Доступна версия " + next.Version;
            if (MessageBox.Show(this, $"Установить версию {next.Version} с GitHub? Звонилка перезапустится.",
                "Обновление Звонилки", MessageBoxButton.YesNo, MessageBoxImage.Question) != MessageBoxResult.Yes) return;
            installing = true;
            Status.Text = "Скачиваем и проверяем обновление…";
            await Updater.InstallAsync(next);
            installing = false;
            Close();
        }
        catch (Exception ex)
        {
            Status.Text = ex switch
            {
                InvalidDataException => "Файл не прошёл проверку. Установка отменена.",
                UnauthorizedAccessException or IOException => "Нет доступа к файлу. Перенесите Звонилку в доступную для записи папку.",
                _ => "Не удалось обновить приложение. Проверьте доступ к GitHub и повторите позже."
            };
        }
        finally { installing = false; Update.IsEnabled = Home.IsEnabled = true; }
    }
}
