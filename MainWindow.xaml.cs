using System;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Windows.Interop;
using System.Net;
using System.Net.Sockets;
using System.Security.Authentication;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Threading;

namespace Zvonilka;

public partial class MainWindow : Window
{
    private readonly DispatcherTimer tick = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(100) };
    private readonly Stopwatch watch = new Stopwatch();
    private CancellationTokenSource? session;
    private Offer? offer;
    private Punch? punch;
    private string? reply;
    private TimeSpan? replyAccepted;
    private AudioCall? call;
    private bool muted, deafened, closing, installing;
    [DllImport("dwmapi.dll")]
    private static extern int DwmSetWindowAttribute(IntPtr window, int attribute, ref int value, int size);

    private static void DarkFrame(Window window)
    {
        window.SourceInitialized += (_, _) =>
        {
            var handle = new WindowInteropHelper(window).Handle;
            int enabled = 1;
            if (DwmSetWindowAttribute(handle, 20, ref enabled, sizeof(int)) != 0)
                DwmSetWindowAttribute(handle, 19, ref enabled, sizeof(int));
            int square = 1;
            DwmSetWindowAttribute(handle, 33, ref square, sizeof(int));
        };
    }

    public MainWindow()
    {
        InitializeComponent();
        DarkFrame(this);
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
        var dialog = new Window
        {
            Owner = this, Title = "Лицензии библиотек", Width = 620, Height = 470,
            WindowStartupLocation = WindowStartupLocation.CenterOwner,
            Content = new TextBox { Text = text.ReadToEnd(), IsReadOnly = true,
                TextWrapping = TextWrapping.Wrap, VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
                Background = Background, Foreground = Foreground, Padding = new Thickness(16) }
        };
        DarkFrame(dialog);
        dialog.ShowDialog();
    }

    private void NetworkClick(object sender, RoutedEventArgs e)
    {
        var open = Network.Visibility != Visibility.Visible;
        Network.Visibility = open ? Visibility.Visible : Visibility.Collapsed;
        NetworkToggle.Content = open ? "−  Сеть" : "+  Сеть";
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
        Mic.Background = (Brush)FindResource(muted ? "Off" : "Panel");
        Speaker.Background = (Brush)FindResource(deafened ? "Off" : "Panel");
        if (call == null) return;
        call.Muted = muted;
        call.Deafened = deafened;
    }


    private void RefreshCall()
    {
        if (Waiting.IsVisible)
        {
            var remaining = TimeSpan.FromMinutes(10) - watch.Elapsed;
            Countdown.Text = remaining.ToString(@"mm\:ss");
            if (replyAccepted is TimeSpan start)
            {
                int seconds = 45 - (int)(watch.Elapsed - start).TotalSeconds;
                Detail.Text = seconds > 0 ? $"Ответ принят. Пробуем подключиться ещё {seconds} с." :
                    "Нет связи. Попробуйте поменяться ролями или использовать общую VPN.";
            }
        }
        if (call == null || !Calling.IsVisible) return;
        Duration.Text = watch.Elapsed.ToString(@"hh\:mm\:ss");
        Level.Value = muted ? 0 : call.LocalLevel;
        Incoming.Value = call.RemoteLevel;
        Remote.Text = call.PeerMuted ? "У собеседника выключен микрофон" : "Голос собеседника";
    }

    private void CopyClick(object sender, RoutedEventArgs e) => CopyInvitation();

    private void CopyInvitation()
    {
        var text = reply ?? offer?.Link;
        if (text == null) return;
        try
        {
            Clipboard.SetText(text);
            if (reply == null) Copy.Content = "Скопировать ещё раз";
            Status.Text = reply == null ? "Ссылка скопирована. Отправьте её другу." :
                "Ответ скопирован. Отправьте его создателю комнаты.";
        }
        catch { Status.Text = "Буфер обмена занят. Попробуйте ещё раз."; }
    }

    private void ApplyReplyClick(object sender, RoutedEventArgs e)
    {
        if (offer == null || punch == null) return;
        try
        {
            punch.SetReply(offer.ReadReply(Clipboard.GetText()));
            replyAccepted = watch.Elapsed;
            Status.Text = "";
        }
        catch (FormatException) { Status.Text = "Скопируйте ответный код этой комнаты. Он начинается с zvr_"; }
        catch (ExternalException) { Status.Text = "Буфер обмена занят. Попробуйте ещё раз."; }
    }

    private void EndClick(object sender, RoutedEventArgs e)
    {
        End.IsEnabled = false;
        session?.Cancel();
    }

    private async void HostClick(object sender, RoutedEventArgs e) => await StartAsync(null);

    private async void JoinClick(object sender, RoutedEventArgs e)
    {
        try { await StartAsync(Offer.Parse(Clipboard.GetText())); }
        catch (FormatException ex) { Status.Text = ex.Message; }
        catch (ExternalException) { Status.Text = "Буфер обмена занят. Попробуйте ещё раз."; }
    }

    private async Task<IVoiceLink> HostAsync(CancellationToken token)
    {
        IPAddress? manual = null;
        if (ManualAddress.Text.Trim().Length != 0 &&
            (!IPAddress.TryParse(ManualAddress.Text.Trim(), out manual) || !Invitation.ValidAddress(manual)))
            throw new InvalidOperationException("Проверьте дополнительный IP в разделе «Сеть».");
        using var waiting = CancellationTokenSource.CreateLinkedTokenSource(token);
        try
        {
            return await DirectCall.Host(AutoMap.IsChecked == true, manual, (code, udp, details) =>
            {
                waiting.CancelAfter(TimeSpan.FromMinutes(10));
                offer = code;
                punch = udp;
                ApplyReply.Visibility = udp == null ? Visibility.Collapsed : Visibility.Visible;
                Detail.Text = details;
                Copy.Content = "Скопировать приглашение";
                End.Content = "Закрыть комнату";
                Waiting.Visibility = Visibility.Visible;
                CopyInvitation();
                watch.Restart();
                tick.Start();
                RefreshCall();
            }, waiting.Token, message => Detail.Text = message);
        }
        catch (Exception) when (waiting.IsCancellationRequested && !token.IsCancellationRequested)
        {
            throw new TimeoutException("Время ожидания истекло. Создайте новую комнату.");
        }
    }

    private void ShowReply(string? code)
    {
        reply = code;
        Status.Text = code == null ? "STUN не ответил. Пробуем прямое подключение…" : "";
        CopyReply.Content = "Скопировать ответ";
        ReplyPanel.Visibility = code == null ? Visibility.Collapsed : Visibility.Visible;
    }

    private async Task StartAsync(Offer? invite)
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
                await DirectCall.Join(invite, AutoMap.IsChecked == true, ShowReply, current.Token,
                    message => Status.Text = message);
            Waiting.Visibility = ReplyPanel.Visibility = Visibility.Collapsed;
            Protocol.Text = "На связи  ·  " + link.Protocol;
            current.Token.ThrowIfCancellationRequested();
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
                DllNotFoundException or BadImageFormatException => "Не удалось загрузить шумоподавление. Проверьте сборку приложения.",
                AuthenticationException => "Не удалось подтвердить приглашение. Попросите новый код.",
                SocketException { SocketErrorCode: SocketError.AddressAlreadyInUse } when invite == null && call == null => "Порт 45831 занят. Закройте другую комнату.",
                InvalidOperationException when call == null => ex.Message,
                _ when call != null => "Связь прервана или собеседник завершил звонок.",
                _ => "Нет соединения. Создайте новую комнату или поменяйтесь ролями."
            };
        }
        finally
        {
            if (current.IsCancellationRequested) Status.Text = "";
            session = null;
            offer = null;
            punch = null;
            reply = null;
            replyAccepted = null;
            ReplyPanel.Visibility = Visibility.Collapsed;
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
